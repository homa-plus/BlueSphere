//! Keeps records that cannot be decoded (#142). The chunk stays unloaded. Keep the original bytes for diagnosis:
//! `<dimension>/unreadable/<stream>.<x>.<z>.<content hash>.bin`, exactly as stored (Anvil: the
//! compression byte and the compressed NBT; own format: the zstd frame). Records the region
//! file itself cannot read (a bad length, a failed checksum) are kept the same way by the file,
//! as `.raw` with the bytes found on disk ([`keep_raw`]).

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::store::{ChunkCodec, Decoded, RecordMeta, TooOldRecord};
use soulshale_chunk::{ChunkStatus, ProtoChunk};

use crate::files;
use crate::set_aside::{self, MAX_VALUES, SetAside};

/// Copies the bytes of a record that the region file in `folder` (`<dimension>/region`,
/// `entities` or `poi`) cannot read into `<dimension>/unreadable/`, for diagnosis.
pub fn keep_raw(folder: &Path, pos: ChunkPos, bytes: &[u8]) {
    let stream = match folder.file_name().and_then(|n| n.to_str()) {
        Some("region") | None => "chunk",
        Some(name) => name,
    };
    let dir = folder.parent().unwrap_or(folder).join("unreadable");
    write_kept(&dir, stream, pos, bytes, "raw");
}

/// Keeps one copy per record content: the same unreadable record read again (each time the
/// chunk loads) is not copied again.
fn write_kept(dir: &Path, stream: &str, pos: ChunkPos, bytes: &[u8], extension: &str) {
    let hash = twox_hash::XxHash3_64::oneshot(bytes);
    let path = dir.join(format!(
        "{stream}.{}.{}.{hash:016x}.{extension}",
        pos.x, pos.z
    ));
    if path.exists() {
        return;
    }
    match files::write_atomic(&path, bytes, false) {
        Ok(()) => log::warn!(
            "Kept the unreadable {stream} record of chunk {}, {} in {}",
            pos.x,
            pos.z,
            path.display()
        ),
        Err(e) => log::error!(
            "Couldn't keep the unreadable {stream} record of chunk {}, {} in {}: {e}",
            pos.x,
            pos.z,
            path.display()
        ),
    }
}

/// A codec that copies every record it cannot decode into `dir` before it returns the error.
#[derive(Debug)]
pub struct KeepUnreadable<C> {
    inner: C,
    blocked: Option<Arc<crate::service::Blocked>>,
    dir: PathBuf,
    /// Most block entities or entities of a chunk a record holds together; the largest above
    /// it, and those that cannot be encoded, go to `aside`.
    limit: usize,
    aside: SetAside,
}

impl<C: ChunkCodec> KeepUnreadable<C> {
    /// `inner` with unreadable records kept in `dir` (created when needed).
    pub fn new(inner: C, dir: PathBuf) -> Self {
        KeepUnreadable {
            inner,
            aside: SetAside::new(set_aside::folder(dir.parent().unwrap_or(&dir))),
            dir,
            blocked: None,
            limit: MAX_VALUES,
        }
    }

    /// Lowers the size above which the largest values are set aside, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    /// Encodes `chunk`; if that fails or its values are too large, without those that do not
    /// fit or cannot be encoded, once each is kept in its own file. `values`: the lengths of
    /// the values this record holds; `without` leaves out all but the given ones; `keep` writes
    /// one to its file.
    fn encode_or_split(
        &self,
        chunk: &ProtoChunk,
        values: &[usize],
        encode: impl Fn(&ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)>,
        only: impl Fn(&mut ProtoChunk, &dyn Fn(usize) -> bool),
        keep: impl Fn(usize) -> io::Result<()>,
    ) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        let encode = |chunk: &ProtoChunk| {
            catch_unwind(AssertUnwindSafe(|| encode(chunk))).unwrap_or_else(|_| {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the record cannot be encoded",
                ))
            })
        };
        let some = |wanted: &dyn Fn(usize) -> bool| {
            let mut part = chunk.clone();
            only(&mut part, wanted);
            encode(&part)
        };
        let mut out = set_aside::largest_over(values, self.limit);
        if out.is_empty() {
            let error = match encode(chunk) {
                Ok(record) => return Ok(record),
                Err(e) => e,
            };
            // The rest of the chunk cannot be encoded either: no value is to blame.
            if some(&|_| false).is_err() {
                return Err(error);
            }
            out = (0..values.len())
                .filter(|&i| some(&|other| other == i).is_err())
                .collect();
        }
        for &i in &out {
            keep(i)?;
        }
        some(&|i| !out.contains(&i))
    }

    pub(crate) fn guard(mut self, blocked: Arc<crate::service::Blocked>) -> Self {
        self.blocked = Some(blocked);
        self
    }

    /// Runs `decode`; a panic in it is an error too, so its record is kept as well.
    fn keep<T>(
        &self,
        stream: &str,
        pos: ChunkPos,
        bytes: &[u8],
        decode: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode)).unwrap_or_else(|_| {
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("chunk {pos:?}: the {stream} record cannot be decoded"),
                ))
            });
        if let Err(e) = &result
            && let Some(blocked) = &self.blocked
        {
            blocked.chunk(pos, e);
        }
        // A record too old to upgrade stays where it is: its chunk is never saved over it.
        // A lack of memory says nothing about the record.
        if let Err(e) = &result
            && TooOldRecord::of(e).is_none()
            && e.kind() != io::ErrorKind::OutOfMemory
        {
            write_kept(&self.dir, stream, pos, bytes, "bin");
        }
        result
    }
}

impl<C: ChunkCodec> ChunkCodec for KeepUnreadable<C> {
    fn decode(
        &self,
        pos: ChunkPos,
        meta: &RecordMeta,
        bytes: &[u8],
    ) -> io::Result<Decoded<ProtoChunk>> {
        self.keep("chunk", pos, bytes, || self.inner.decode(pos, meta, bytes))
    }

    fn stored_status(
        &self,
        pos: ChunkPos,
        meta: &RecordMeta,
        bytes: &[u8],
    ) -> io::Result<ChunkStatus> {
        // Not kept aside: only a load does that.
        self.inner.stored_status(pos, meta, bytes)
    }

    fn encode(&self, chunk: &ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        let sizes: Vec<usize> = chunk.block_entities.iter().map(|e| e.nbt.len()).collect();
        self.encode_or_split(
            chunk,
            &sizes,
            |chunk| self.inner.encode(chunk),
            |part, wanted| {
                let mut i = 0..;
                part.block_entities.retain(|_| i.next().is_some_and(wanted));
            },
            |i| {
                let Some(e) = chunk.block_entities.get(i) else {
                    return Ok(());
                };
                let (x, y, z) = (e.pos.x, e.pos.y, e.pos.z);
                self.aside.write(
                    &format!("block.{x}.{y}.{z}"),
                    &format!("The content of the block at {x} {y} {z}"),
                    &e.nbt,
                )
            },
        )
    }

    fn decode_entities(
        &self,
        pos: ChunkPos,
        meta: &RecordMeta,
        bytes: &[u8],
    ) -> io::Result<Decoded<Vec<Arc<[u8]>>>> {
        self.keep("entities", pos, bytes, || {
            self.inner.decode_entities(pos, meta, bytes)
        })
    }

    fn encode_entities(&self, chunk: &ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        let sizes: Vec<usize> = chunk.entities.iter().map(|e| e.len()).collect();
        self.encode_or_split(
            chunk,
            &sizes,
            |chunk| self.inner.encode_entities(chunk),
            |part, wanted| {
                let mut i = 0..;
                part.entities.retain(|_| i.next().is_some_and(wanted));
            },
            |i| {
                let Some(nbt) = chunk.entities.get(i) else {
                    return Ok(());
                };
                let name = set_aside::entity_name(nbt)
                    .unwrap_or_else(|| format!("{:016x}", twox_hash::XxHash3_64::oneshot(nbt)));
                let ChunkPos { x, z } = chunk.pos;
                self.aside.write(
                    &format!("entity.{name}"),
                    &format!("The entity {name} in chunk {x}, {z}"),
                    nbt,
                )
            },
        )
    }

    fn decode_poi(
        &self,
        pos: ChunkPos,
        meta: &RecordMeta,
        bytes: &[u8],
    ) -> io::Result<Decoded<Option<Arc<[u8]>>>> {
        self.keep("poi", pos, bytes, || {
            self.inner.decode_poi(pos, meta, bytes)
        })
    }

    fn encode_poi(&self, chunk: &ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        self.inner.encode_poi(chunk)
    }

    fn chunks_per_job(&self) -> usize {
        self.inner.chunks_per_job()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk_nbt::tests::{codec, golden};
    use crate::own_codec::{DEFAULT_LEVEL, OwnCodec};

    /// A record that does not decode is copied aside unchanged, once; the error is passed on.
    #[test]
    fn unreadable_records_are_kept() {
        let chunks = golden();
        let anvil = codec(&chunks);
        let dir = std::env::temp_dir().join(format!("soulshale-unreadable-{}", std::process::id()));
        let _ = soulshale_platform::fs::remove_dir_all(&dir);
        let keeping = KeepUnreadable::new(OwnCodec::new(anvil.info(), DEFAULT_LEVEL), dir.clone());
        let pos = ChunkPos::new(-8, -15);
        let bytes = b"not a zstd frame";
        // Asking for its status only leaves it alone.
        let status = keeping.stored_status(pos, &RecordMeta::default(), bytes);
        assert!(status.is_err());
        assert!(!dir.exists());
        assert!(keeping.decode(pos, &RecordMeta::default(), bytes).is_err());
        // Read again (the chunk loads again): no second copy.
        assert!(keeping.decode(pos, &RecordMeta::default(), bytes).is_err());
        let kept: Vec<_> = soulshale_platform::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(kept.len(), 1);
        let name = kept[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("chunk.-8.-15.") && name.ends_with(".bin"),
            "{name}"
        );
        assert_eq!(soulshale_platform::fs::read(&kept[0]).unwrap(), bytes);
        soulshale_platform::fs::remove_dir_all(dir).unwrap();
    }

    /// What does not fit into a chunk's record goes to a file of its own, the rest is saved.
    #[test]
    fn the_largest_values_are_set_aside() {
        let chunks = golden();
        let anvil = codec(&chunks);
        let dimension =
            std::env::temp_dir().join(format!("soulshale-aside-{}", std::process::id()));
        let own = OwnCodec::new(anvil.info(), DEFAULT_LEVEL);
        let anvil = crate::AnvilCodec::new(anvil.info(), crate::Compression::Deflate);
        let (pos, bytes, _) = &chunks[0];
        let mut chunk = anvil.nbt().read_bytes(*pos, bytes).unwrap().value;
        let value = |uuid: i32, size: usize| -> Arc<[u8]> {
            let nbt = soulshale_nbt::Compound::new()
                .with("id", "minecraft:chest")
                .with("UUID", vec![0, 0, 0, uuid])
                .with("x", pos.x * 16 + uuid)
                .with("y", 70)
                .with("z", pos.z * 16)
                .with("data", soulshale_nbt::Tag::ByteArray(vec![1; size]));
            let mut out = Vec::new();
            soulshale_nbt::write::write_stored_compound(&nbt, &mut out).unwrap();
            out.into()
        };
        let at = |i: i32| soulshale_base::BlockPos::new(pos.x * 16 + i, 70, pos.z * 16);
        chunk.block_entities = [100, 9000, 200]
            .iter()
            .zip(0..)
            .map(|(&size, i)| soulshale_chunk::slots::BlockEntityData {
                pos: at(i),
                kind: None,
                nbt: value(i, size),
            })
            .collect();
        chunk.entities = vec![value(1, 100), value(2, 9000)];
        let codecs: [Box<dyn ChunkCodec>; 2] = [
            Box::new(KeepUnreadable::new(anvil, dimension.join("unreadable")).with_limit(5000)),
            Box::new(KeepUnreadable::new(own, dimension.join("unreadable")).with_limit(5000)),
        ];
        for codec in codecs {
            let _ = std::fs::remove_dir_all(&dimension);
            let (meta, record) = codec.encode(&chunk).unwrap();
            let read = codec.decode(*pos, &meta, &record).unwrap().value;
            let left: Vec<_> = read.block_entities.iter().map(|e| e.pos).collect();
            assert_eq!(left, [at(0), at(2)]);
            let (meta, record) = codec.encode_entities(&chunk).unwrap();
            let read = codec.decode_entities(*pos, &meta, &record).unwrap().value;
            assert_eq!(read.len(), 1);
            let aside = dimension.join("set-aside");
            let soulshale_base::BlockPos { x, y, z } = at(1);
            for name in [
                format!("block.{x}.{y}.{z}.nbt"),
                "entity.00000000-0000-0000-0000-000000000002.nbt".to_owned(),
            ] {
                let kept = files::read_gzip_nbt(&aside.join(&name)).unwrap().unwrap();
                assert!(
                    matches!(kept.get("data"), Some(soulshale_nbt::Tag::ByteArray(b)) if b.len() == 9000),
                    "{name}"
                );
            }
            assert_eq!(std::fs::read_dir(&aside).unwrap().count(), 2);
        }
        std::fs::remove_dir_all(&dimension).unwrap();
    }
}
