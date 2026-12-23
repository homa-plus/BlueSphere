//! Vanilla's `retrogen` tag: the generation steps a chunk of an older version runs again. Two
//! kinds exist. A chunk of any version before 26.4 runs the `biomes` step again (its biomes per
//! block, [`ProtoChunk::biome_retrogen`]); one whose overworld ended at Y 0 runs the steps from
//! an early status on, below its terrain ([`Retrogen`]).

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::Retrogen;
use soulshale_chunk::{ChunkStatus, ProtoChunk};
use soulshale_data::names;
use soulshale_nbt::{Budget, Compound, List, Tag};

use super::{ReadError, invalid, push_entry};

/// The status of a stored chunk with its retrogen.
pub(super) struct Loaded {
    /// The status generation goes on from.
    pub status: ChunkStatus,
    /// [`ProtoChunk::biome_retrogen`].
    pub biome_retrogen: bool,
    /// [`ProtoChunk::retrogen`].
    pub retrogen: Option<Retrogen>,
}

/// What a chunk stored at `status` with the tag `retrogen` still has to do. The tag of a
/// [`Loaded::retrogen`] goes into `extra` as it is.
pub(super) fn read(
    status: ChunkStatus,
    tag: Option<Tag>,
    pos: ChunkPos,
    extra: &mut Vec<u8>,
) -> Result<Loaded, ReadError> {
    let mut loaded = Loaded {
        status,
        biome_retrogen: false,
        retrogen: None,
    };
    let Some(Tag::Compound(tag)) = tag else {
        return Ok(loaded);
    };
    let rerun = rerun(&tag);
    // `noise_biomes` stands before the `biomes` step, which only that status can still run.
    let zoom = status == ChunkStatus::Biomes && rerun.iter().any(|name| is_biomes(name));
    let retrogen = below_zero(&tag);
    if zoom {
        let target = target(&tag)
            .ok_or_else(|| invalid(format!("chunk {pos:?}: retrogen without a target status")))?;
        // `RetroGen.getNextStatus`: on to the step before the next one that runs again.
        while loaded.status < target
            && let Some(next) = loaded.status.next()
            && !rerun
                .iter()
                .any(|name| !is_biomes(name) && ChunkStatus::by_name(name) == Some(next))
        {
            loaded.status = next;
        }
        // Before the terrain step, that step zooms them.
        loaded.biome_retrogen = loaded.status > ChunkStatus::Biomes;
    }
    loaded.retrogen = retrogen.filter(|r| loaded.status < r.target);
    if loaded.retrogen.is_some() {
        push_entry(extra, "retrogen", &Tag::Compound(tag))?;
    }
    Ok(loaded)
}

/// The steps still to run below the terrain of a chunk at `status`, by its stored tags `extra`
/// (the own format). `extra` then has the tag last, like a chunk [`read`] from Anvil, or not any
/// more once the steps are done: the own format stores the tags the chunk was loaded with.
pub(crate) fn take_from_extra(
    extra: &mut Option<Arc<[u8]>>,
    status: ChunkStatus,
) -> Option<Arc<Retrogen>> {
    // A root entry: compound type, name length 8, name.
    const ENTRY: &[u8] = b"\x0a\x00\x08retrogen";
    let bytes = extra.as_deref()?;
    if !bytes.windows(ENTRY.len()).any(|w| w == ENTRY) {
        return None;
    }
    let mut budget = Budget::record(bytes.len());
    let tag = soulshale_nbt::read::read_network(&mut &bytes[..], &mut budget).ok()??;
    let Tag::Compound(mut tags) = tag else {
        return None;
    };
    let tag = tags.remove("retrogen")?;
    let retrogen = below_zero(tag.as_compound()?).filter(|r| status < r.target);
    if retrogen.is_some() {
        tags.insert("retrogen", tag);
    }
    let mut kept = Vec::with_capacity(bytes.len());
    if soulshale_nbt::write::write_network_compound(&tags, &mut kept).is_ok() {
        *extra = (!tags.is_empty()).then(|| kept.into());
    }
    retrogen.map(Arc::new)
}

/// Writes the status of a chunk and its retrogen. A chunk still waiting for its biomes per
/// block is stored like Vanilla's `MoveNoiseBiomesFix` leaves it: at `noise_biomes`, with the
/// `biomes` step to run again and the ones after its status.
pub(super) fn write_status(root: &mut Compound, chunk: &ProtoChunk) {
    let stored = root.remove("retrogen");
    let stored = match stored {
        Some(Tag::Compound(tag)) if chunk.retrogen.is_some() => Some(tag),
        _ => None,
    };
    if !chunk.biome_retrogen || chunk.status <= ChunkStatus::Biomes {
        root.insert("status", chunk.status.name());
        if let Some(tag) = stored {
            root.insert("retrogen", tag);
        }
        return;
    }
    root.insert("status", ChunkStatus::Biomes.name());
    let mut tag =
        stored.unwrap_or_else(|| Compound::new().with("target_status", chunk.status.name()));
    let mut steps = vec![Tag::from(names::chunk_status::BIOMES)];
    steps.extend(
        rerun(&tag)
            .into_iter()
            .filter(|name| ChunkStatus::by_name(name).is_some_and(|step| step > chunk.status))
            .map(Tag::from),
    );
    tag.insert("statuses_to_rerun", List(steps));
    root.insert("retrogen", tag);
}

/// The retrogen below Y 0 of a `retrogen` tag, if it is one.
fn below_zero(tag: &Compound) -> Option<Retrogen> {
    let missing = tag.get("missing_bedrock");
    if missing.is_none() && !tag.get_bool_or("has_below_zero_retrogen", false) {
        return None;
    }
    let mut missing_bedrock = [0; 16];
    if let Some(Tag::LongArray(bits)) = missing {
        let rows = bits.iter().flat_map(|bits| bits.to_le_bytes());
        for (i, byte) in rows.enumerate().take(32) {
            missing_bedrock[i / 2] |= if i % 2 == 0 {
                u16::from(byte)
            } else {
                u16::from(byte) << 8
            };
        }
    }
    Some(Retrogen {
        target: target(tag)?,
        missing_bedrock,
    })
}

/// `target_status`.
fn target(tag: &Compound) -> Option<ChunkStatus> {
    ChunkStatus::by_name(tag.get("target_status")?.as_str()?)
}

/// The names of `statuses_to_rerun`.
fn rerun(tag: &Compound) -> Vec<String> {
    match tag.get("statuses_to_rerun") {
        Some(Tag::List(List(list))) => (list.iter().filter_map(Tag::as_str))
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether a status is `biomes`: [`ChunkStatus::by_name`] makes it one with `noise_biomes`.
fn is_biomes(name: &str) -> bool {
    name.strip_prefix("minecraft:").unwrap_or(name) == "biomes"
}
