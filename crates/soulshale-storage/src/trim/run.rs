//! Scanning, trimming and undoing on a dimension's store, one region (or undo file) per call.
//! A live world's [`Guard`] asks the world's owner which chunks are free; [`Offline`] lets
//! every chunk change (tests). Everything runs on the calling thread with background IO
//! priority.
//!
//! A trim of a region: claim its chunks ([`Watch::claim`]), read them, judge them again,
//! write the ones to remove into the undo store and sync it, remove them where the world did
//! not write them meanwhile, take those that stayed out of the undo store again, compact the
//! region files. A crash at any point leaves each chunk in the world, in the undo store or in
//! both; a resumed run redoes the region it was in.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::slots::ChunkCodec;
use soulshale_chunk::store::{
    ChunkStore, Completion, CompletionTarget, DimensionId, Priority, RecordKey, StoreOp,
    StoreResult, Stream, Token,
};

use super::rules::{self, Rules};
use super::trash::{self, Entry, RunDir};
use super::{Keep, Watch};

/// A dimension to trim.
pub struct Target {
    /// Its store, wrapped in a [`super::WatchedStore`].
    pub store: Arc<dyn ChunkStore>,
    /// The watch of that store.
    pub watch: Arc<Watch>,
    /// Its chunk codec.
    pub codec: Arc<dyn ChunkCodec>,
    /// Its id in the store.
    pub dimension: DimensionId,
    /// Its key, e.g. `minecraft:overworld`.
    pub name: String,
    /// Its folder.
    pub dir: PathBuf,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("name", &self.name)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What runs on the owner of the chunks: gets the positions that may change, returns those
/// it changed.
pub type Change = Box<dyn FnOnce(Vec<ChunkPos>) -> Vec<ChunkPos> + Send>;

/// What the owner of the chunks did with the candidates; one in neither list was written
/// meanwhile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owned {
    /// The chunks changed.
    pub changed: Vec<ChunkPos>,
    /// The chunks that may not change now, with the reason.
    pub held: Vec<(ChunkPos, Keep)>,
}

impl From<Vec<ChunkPos>> for Owned {
    fn from(changed: Vec<ChunkPos>) -> Self {
        Owned {
            changed,
            held: Vec::new(),
        }
    }
}

/// The owner of a dimension's chunks.
pub trait Guard {
    /// Runs `change` with those of `candidates` that may change now (not loaded, not being
    /// saved, no player near); `None` if the owner is gone.
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Owned>;
}

/// The guard of a stopped server: every chunk may change.
#[derive(Clone, Copy, Debug, Default)]
pub struct Offline;

impl Guard for Offline {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Owned> {
        Some(change(candidates).into())
    }
}

/// The regions of a dimension that have a file in `folder` (`region`, `entities`, `poi`),
/// sorted.
pub fn region_files(dir: &Path, folder: &str) -> Vec<(i32, i32)> {
    let Ok(entries) = soulshale_platform::fs::read_dir(dir.join(folder)) else {
        return Vec::new();
    };
    let mut out: Vec<(i32, i32)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let rest = name
                .strip_suffix(".mca")
                .or_else(|| name.strip_suffix(".vwr"))?
                .strip_prefix("r.")?;
            let (x, z) = rest.split_once('.')?;
            Some((x.parse().ok()?, z.parse().ok()?))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn ops(store: &dyn ChunkStore, ops: Vec<StoreOp>) -> Vec<StoreResult> {
    crate::blocking::run_with(store, ops, Priority::Background)
}

/// The chunks of a region that have a record in `stream`.
fn present(target: &Target, stream: Stream, region: (i32, i32)) -> io::Result<Vec<ChunkPos>> {
    let positions: Vec<ChunkPos> = (0..32 * 32)
        .map(|i| crate::region::chunk_at(region, i))
        .collect();
    let keys = positions.iter().map(|&pos| {
        StoreOp::Meta(RecordKey {
            dimension: target.dimension,
            pos,
            stream,
        })
    });
    let mut out = Vec::new();
    for (pos, result) in positions.iter().zip(ops(&*target.store, keys.collect())) {
        match result {
            StoreResult::Meta(_) | StoreResult::Record(..) => out.push(*pos),
            StoreResult::Failed(e) => return Err(e),
            _ => {}
        }
    }
    Ok(out)
}

/// The records of `positions` in the three streams.
fn read_streams(target: &Target, positions: &[ChunkPos]) -> Vec<[StoreResult; 3]> {
    let d = target.dimension;
    let list = positions
        .iter()
        .flat_map(|&p| {
            [
                StoreOp::Get(RecordKey::chunk(d, p)),
                StoreOp::Get(RecordKey::entities(d, p)),
                StoreOp::Get(RecordKey::poi(d, p)),
            ]
        })
        .collect();
    let mut results = ops(&*target.store, list).into_iter();
    let mut out = Vec::with_capacity(positions.len());
    while let (Some(a), Some(b), Some(c)) = (results.next(), results.next(), results.next()) {
        out.push([a, b, c]);
    }
    out
}

/// The chunk in the records of a position, `None` without a record of it, and the entities.
type Decoded = (Option<ProtoChunk>, Vec<Arc<[u8]>>);

/// Decodes the records of a position; an error when one of them cannot be read.
fn decode_records(
    target: &Target,
    pos: ChunkPos,
    records: &[StoreResult; 3],
) -> Result<Decoded, Keep> {
    let chunk = match &records[0] {
        StoreResult::Record(meta, bytes) => Some(
            target
                .codec
                .decode(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?
                .value,
        ),
        StoreResult::Missing => None,
        _ => return Err(Keep::Unreadable),
    };
    let entities = match &records[1] {
        StoreResult::Record(meta, bytes) => {
            target
                .codec
                .decode_entities(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?
                .value
        }
        StoreResult::Missing => Vec::new(),
        _ => return Err(Keep::Unreadable),
    };
    match &records[2] {
        StoreResult::Record(meta, bytes) => {
            target
                .codec
                .decode_poi(pos, meta, bytes)
                .map_err(|_| Keep::Unreadable)?;
        }
        StoreResult::Missing => {}
        _ => return Err(Keep::Unreadable),
    }
    Ok((chunk, entities))
}

/// Whether a stored chunk may be trimmed.
fn judge_one(
    target: &Target,
    rules: Rules,
    pos: ChunkPos,
    records: &[StoreResult; 3],
) -> Result<(), Keep> {
    let (chunk, entities) = decode_records(target, pos, records)?;
    let chunk = chunk.ok_or(Keep::Unreadable)?;
    rules::judge(&rules, &chunk, &entities)
}

fn record_len(result: &StoreResult) -> u64 {
    match result {
        StoreResult::Record(_, bytes) => bytes.len() as u64,
        _ => 0,
    }
}

/// A fingerprint of a chunk's records (chunk, entities, POI): FNV-1a over each stream's state
/// and bytes; never 0. A save of the chunk changes it (its `LastUpdate` at least).
pub fn stamp(records: &[StoreResult; 3]) -> u64 {
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(PRIME);
        }
    };
    for record in records {
        match record {
            StoreResult::Record(_, bytes) => {
                eat(&[1]);
                eat(&(bytes.len() as u64).to_le_bytes());
                eat(bytes);
            }
            StoreResult::Missing => eat(&[0]),
            _ => eat(&[2]),
        }
    }
    hash.max(1)
}

/// A stored chunk as [`scan_region`] found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scanned {
    /// The chunk.
    pub pos: ChunkPos,
    /// Why the rules keep it; `None` when they do not.
    pub keep: Option<Keep>,
    /// The ticks players spent near it, 0 when unreadable.
    pub inhabited_ticks: i64,
    /// Bytes of its records.
    pub bytes: u64,
    /// [`stamp`] of its records.
    pub stamp: u64,
}

/// Every stored chunk of a region with what the rules say about it; changes nothing.
///
/// # Errors
/// When the store cannot be read.
pub fn scan_region(target: &Target, rules: Rules, region: (i32, i32)) -> io::Result<Vec<Scanned>> {
    let positions = present(target, Stream::Chunk, region)?;
    let mut out = Vec::with_capacity(positions.len());
    for (&pos, records) in positions.iter().zip(read_streams(target, &positions)) {
        if matches!(records[0], StoreResult::Missing) {
            continue;
        }
        let inhabited_ticks = match &records[0] {
            StoreResult::Record(meta, bytes) => target
                .codec
                .decode(pos, meta, bytes)
                .map_or(0, |c| c.value.inhabited_time),
            _ => 0,
        };
        out.push(Scanned {
            pos,
            keep: judge_one(target, rules, pos, &records).err(),
            inhabited_ticks,
            bytes: records.iter().map(record_len).sum(),
            stamp: stamp(&records),
        });
    }
    Ok(out)
}

/// The places of players in the POI records of one region (lit portals, lodestones), and the
/// POI chunks that cannot be read.
///
/// # Errors
/// When the store cannot be read.
pub fn poi_places(
    target: &Target,
    region: (i32, i32),
) -> io::Result<(Vec<[i32; 3]>, Vec<ChunkPos>)> {
    let positions = present(target, Stream::Poi, region)?;
    let gets = positions
        .iter()
        .map(|&p| StoreOp::Get(RecordKey::poi(target.dimension, p)))
        .collect();
    let (mut places, mut unreadable) = (Vec::new(), Vec::new());
    for (&pos, result) in positions.iter().zip(ops(&*target.store, gets)) {
        let StoreResult::Record(meta, bytes) = result else {
            continue;
        };
        match target
            .codec
            .decode_poi(pos, &meta, &bytes)
            .map(|poi| poi.value)
        {
            Ok(Some(poi)) => places.extend(rules::player_places(&poi)),
            Ok(None) => {}
            Err(_) => unreadable.push(pos),
        }
    }
    Ok((places, unreadable))
}

/// Waits for `n` results of a batch; returns how many failed.
fn wait(inbox: &Receiver<Completion>, n: usize) -> usize {
    let mut got = 0usize;
    let mut failed = 0usize;
    while got < n {
        match inbox.recv() {
            Ok(Completion::Op { result, .. }) => {
                got = got.saturating_add(1);
                if let StoreResult::Failed(e) = result {
                    if failed == 0 {
                        log::warn!("Trim: a record could not be changed: {e}");
                    }
                    failed = failed.saturating_add(1);
                }
            }
            Ok(Completion::Commit { .. }) => {}
            Err(_) => return failed.saturating_add(n.saturating_sub(got)),
        }
    }
    failed
}

/// What a removal did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// For each chunk asked for, in that order: why it stayed, `None` when it was removed.
    pub kept: Vec<Option<Keep>>,
    /// Bytes the record files shrank by.
    pub freed: u64,
}

impl Removed {
    /// The number of chunks removed.
    pub fn count(&self) -> u64 {
        self.kept.iter().filter(|keep| keep.is_none()).count() as u64
    }
}

/// Trims `chunks` of `region` with their [`stamp`] (0: any): claims them, reads them, keeps
/// those whose stamp differs or that the rules keep now, writes the others
/// into the undo store durably and removes them on the owner where they are free and nobody
/// wrote them since the claim; then compacts the region's files. `None` if the owner is gone.
///
/// # Errors
/// When the undo store cannot be written; nothing was removed then.
pub fn remove_region(
    target: &Target,
    rules: Rules,
    (region, chunks): ((i32, i32), &[(ChunkPos, u64)]),
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let positions: Vec<ChunkPos> = chunks.iter().map(|&(pos, _)| pos).collect();
    let mut stamps = chunks.iter().map(|&(_, stamp)| stamp);
    let judge = &mut |pos, records: &[StoreResult; 3]| {
        // Changed since the scan (saved again, loaded and written, generated anew): it stays.
        if stamps.next().is_some_and(|s| s != 0 && s != stamp(records)) {
            return Err(Keep::Changed);
        }
        judge_one(target, rules, pos, records)
    };
    claimed(target, (region, &positions), judge, run, guard)
}

/// Removes the chunks `positions` of `region` like [`remove_region`], whatever they hold:
/// only one with an unreadable record stays, which could not be put back. Entities and POI go
/// also where no chunk is stored with them.
///
/// # Errors
/// When the undo store cannot be written; nothing was removed then.
pub fn remove_chosen(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let judge = &mut |pos, records: &[StoreResult; 3]| {
        if records.iter().all(|r| matches!(r, StoreResult::Missing)) {
            return Err(Keep::Missing);
        }
        decode_records(target, pos, records).map(|_| ())
    };
    claimed(target, (region, positions), judge, run, guard)
}

/// Whether the records of a chunk may go; called once for each chunk, in order.
type Judge<'a> = dyn FnMut(ChunkPos, &[StoreResult; 3]) -> Result<(), Keep> + 'a;

/// [`remove_judged`] with the chunks claimed, one removal at a time.
fn claimed(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    judge: &mut Judge<'_>,
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let _alone = target.watch.alone();
    target.watch.claim(positions);
    let result = remove_judged(target, (region, positions), judge, run, guard);
    target.watch.release(positions);
    result
}

/// Removes those of the claimed chunks `judge` lets go.
fn remove_judged(
    target: &Target,
    (region, positions): ((i32, i32), &[ChunkPos]),
    judge: &mut Judge<'_>,
    run: &RunDir,
    guard: &dyn Guard,
) -> io::Result<Option<Removed>> {
    let mut entries = Vec::new();
    let mut candidates = Vec::new();
    let mut kept = Vec::with_capacity(positions.len());
    for (&pos, records) in positions.iter().zip(read_streams(target, positions)) {
        let judged = judge(pos, &records);
        // A record that failed to load is lost without a copy: the chunk stays whole.
        if records.iter().any(|r| matches!(r, StoreResult::Failed(_))) {
            kept.push(Some(Keep::Unreadable));
            continue;
        }
        kept.push(judged.err());
        if judged.is_err() {
            continue;
        }
        candidates.push(pos);
        for (stream, record) in [Stream::Chunk, Stream::Entities, Stream::Poi]
            .into_iter()
            .zip(records)
        {
            if let StoreResult::Record(meta, bytes) = record {
                entries.push(Entry {
                    stream,
                    pos,
                    meta,
                    bytes,
                });
            }
        }
    }
    if candidates.is_empty() {
        return Ok(Some(Removed { kept, freed: 0 }));
    }
    // Durable before anything is removed.
    let file = run.write_batch(region, &entries)?;
    let (to, inbox) = CompletionTarget::channel();
    let watch = Arc::clone(&target.watch);
    let d = target.dimension;
    let change: Change = Box::new(move |free| {
        watch.change_untouched(
            &free,
            &mut |pos| {
                vec![
                    StoreOp::Delete(RecordKey::chunk(d, pos)),
                    StoreOp::Delete(RecordKey::entities(d, pos)),
                    StoreOp::Delete(RecordKey::poi(d, pos)),
                ]
            },
            Token(0),
            to,
        )
    });
    let all = candidates.len();
    let Some(Owned { changed, held }) = guard.on_owner(candidates, change) else {
        return Ok(None);
    };
    wait(&inbox, changed.len().saturating_mul(3));
    let removed: FxHashSet<ChunkPos> = changed.into_iter().collect();
    let held: FxHashMap<ChunkPos, Keep> = held.into_iter().collect();
    for (pos, keep) in positions.iter().zip(&mut kept) {
        if keep.is_none() && !removed.contains(pos) {
            *keep = Some(held.get(pos).copied().unwrap_or(Keep::Changed));
        }
    }
    if removed.len() < all {
        // What stayed in the world must not come back from the undo store later, with items
        // taken out of it meanwhile.
        entries.retain(|e| removed.contains(&e.pos));
        if let Err(e) = trash::replace_batch(&file, &entries) {
            log::warn!(
                "Trim: {} still holds chunks that stayed in the world: {e}",
                file.display()
            );
        }
    }
    let freed = if removed.is_empty() {
        0
    } else {
        compact(target, region)
    };
    Ok(Some(Removed { kept, freed }))
}

/// Compacts the files of a region; the bytes they shrank by.
fn compact(target: &Target, region: (i32, i32)) -> u64 {
    let mut freed = 0u64;
    for stream in [Stream::Chunk, Stream::Entities, Stream::Poi] {
        match target.store.compact(stream, region) {
            Ok(Some((before, after))) => {
                freed = freed.saturating_add(before.saturating_sub(after));
            }
            Ok(None) => {}
            Err(e) => log::warn!(
                "Trim: region {} {} of {} was not compacted: {e}",
                region.0,
                region.1,
                target.name
            ),
        }
    }
    freed
}

/// What [`restore_file`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRestored {
    /// The undo file is damaged; nothing was put back.
    Damaged,
    /// The owner is gone; nothing was put back.
    Gone,
    /// Chunks put back, and chunks left as they are (generated again, loaded, players near).
    Done {
        /// Chunks put back.
        restored: u64,
        /// Chunks left as they are.
        present: u64,
    },
}

/// Puts back the chunks of one undo file where the world holds none now, commits them and
/// takes them out of the file: put back again later, after a second removal, they would double
/// what players took out of them.
///
/// # Errors
/// When the store fails or the file cannot be written again.
pub fn restore_file(target: &Target, file: &Path, guard: &dyn Guard) -> io::Result<FileRestored> {
    let _alone = target.watch.alone();
    let mut entries = match trash::read_batch(file) {
        Ok(entries) => entries,
        Err(e) => {
            log::error!("Trim undo: {e}; its chunks cannot be put back");
            return Ok(FileRestored::Damaged);
        }
    };
    let mut by_pos: FxHashMap<ChunkPos, Vec<Entry>> = FxHashMap::default();
    for entry in &entries {
        by_pos.entry(entry.pos).or_default().push(entry.clone());
    }
    let mut positions: Vec<ChunkPos> = by_pos.keys().copied().collect();
    positions.sort_unstable();
    target.watch.claim(&positions);
    let result = restore(target, &positions, by_pos, guard);
    target.watch.release(&positions);
    let Some(restored) = result? else {
        return Ok(FileRestored::Gone);
    };
    if !restored.is_empty() {
        crate::blocking::commit(&*target.store)?;
        entries.retain(|e| !restored.contains(&e.pos));
        trash::replace_batch(file, &entries).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "{} chunks are back in the world, but {} still holds them ({e}): delete this trim",
                    restored.len(),
                    file.display()
                ),
            )
        })?;
    }
    let restored = restored.len() as u64;
    Ok(FileRestored::Done {
        restored,
        present: (positions.len() as u64).saturating_sub(restored),
    })
}

/// Puts back the claimed chunks of one undo file that are missing: which ones, `None` if the
/// owner is gone.
fn restore(
    target: &Target,
    positions: &[ChunkPos],
    by_pos: FxHashMap<ChunkPos, Vec<Entry>>,
    guard: &dyn Guard,
) -> io::Result<Option<FxHashSet<ChunkPos>>> {
    let d = target.dimension;
    let metas = positions
        .iter()
        .flat_map(|&p| {
            [
                StoreOp::Meta(RecordKey::chunk(d, p)),
                StoreOp::Meta(RecordKey::entities(d, p)),
                StoreOp::Meta(RecordKey::poi(d, p)),
            ]
        })
        .collect();
    let mut missing = Vec::new();
    let mut results = ops(&*target.store, metas).into_iter();
    for &pos in positions {
        let mut empty = true;
        for _ in 0..3 {
            match results.next() {
                Some(StoreResult::Missing) => {}
                Some(StoreResult::Failed(e)) => return Err(e),
                _ => empty = false,
            }
        }
        if empty {
            // The undo file may predate a format switch.
            for entry in &by_pos[&pos] {
                match entry.stream {
                    Stream::Chunk => {
                        target.codec.decode(pos, &entry.meta, &entry.bytes)?;
                    }
                    Stream::Entities => {
                        target
                            .codec
                            .decode_entities(pos, &entry.meta, &entry.bytes)?;
                    }
                    Stream::Poi => {
                        target.codec.decode_poi(pos, &entry.meta, &entry.bytes)?;
                    }
                }
            }
            missing.push(pos);
        }
    }
    let counts: FxHashMap<ChunkPos, usize> = by_pos.iter().map(|(p, e)| (*p, e.len())).collect();
    let (to, inbox) = CompletionTarget::channel();
    let watch = Arc::clone(&target.watch);
    let change: Change = Box::new(move |free| {
        watch.change_untouched(
            &free,
            &mut |pos| {
                by_pos.get(&pos).map_or_else(Vec::new, |entries| {
                    entries
                        .iter()
                        .map(|e| StoreOp::Put {
                            key: RecordKey {
                                dimension: d,
                                pos,
                                stream: e.stream,
                            },
                            meta: e.meta,
                            bytes: Arc::clone(&e.bytes),
                        })
                        .collect()
                })
            },
            Token(0),
            to,
        )
    });
    let Some(Owned { changed, .. }) = guard.on_owner(missing, change) else {
        return Ok(None);
    };
    let n = changed
        .iter()
        .map(|p| counts.get(p).copied().unwrap_or(0))
        .sum();
    let failed = wait(&inbox, n);
    if failed > 0 {
        return Err(io::Error::other(format!(
            "{failed} records could not be put back"
        )));
    }
    Ok(Some(changed.into_iter().collect()))
}

#[cfg(test)]
mod tests;
