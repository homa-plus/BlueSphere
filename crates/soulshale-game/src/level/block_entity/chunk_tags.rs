//! The block entities of a chunk as its chunk packet carries them.

use soulshale_base::hash::FxHashSet;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::packet::BlockEntityWire;
use soulshale_data::block::BlockState;
use soulshale_world::chunks::Chunks;

use super::{BlockEntities, update_tag};

/// A block entity in a chunk packet: position, type and update tag.
pub type ChunkTag = (BlockPos, u32, Vec<u8>);

/// The update tags of the live block entities of a chunk (`getUpdateTag`), from the level.
pub fn live_chunk_tags(
    chunks: &Chunks,
    block_entities: &BlockEntities,
    pos: ChunkPos,
) -> Vec<ChunkTag> {
    let mut tags = Vec::new();
    for (bpos, entity) in block_entities.in_chunk(pos) {
        let Some(id) = chunks.block(bpos) else {
            continue;
        };
        let state = BlockState(id);
        let kind = state.block().info().block_entity;
        if kind == u16::MAX {
            continue;
        }
        let mut nbt = Vec::new();
        // An empty update tag goes out as no tag at all (`BlockEntityInfo.create`).
        match update_tag(entity, state) {
            Some(tag) if !tag.is_empty() => {
                if soulshale_nbt::write::write_network_compound(&tag, &mut nbt).is_err() {
                    nbt = vec![0];
                }
            }
            _ => nbt.push(0),
        }
        tags.push((bpos, u32::from(kind), nbt));
    }
    tags
}

/// Adds the stored block entities of kinds the level does not model, with their type only,
/// after the live ones ([`live_chunk_tags`]).
pub fn add_stored_chunk_tags(tags: &mut Vec<ChunkTag>, chunk: &ProtoChunk) {
    if chunk.block_entities.is_empty() {
        return;
    }
    let mut known: FxHashSet<BlockPos> = tags.iter().map(|(p, _, _)| *p).collect();
    for be in &chunk.block_entities {
        if let Some(kind) = be.kind
            && known.insert(be.pos)
        {
            tags.push((be.pos, u32::from(kind), vec![0]));
        }
    }
}

/// `tags` as the packet encoder takes them.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "block positions inside a chunk: masked to 0..16 before the cast"
)]
pub fn chunk_tags_wire(tags: &[ChunkTag]) -> Vec<BlockEntityWire<'_>> {
    tags.iter()
        .filter_map(|(bpos, kind, nbt)| {
            Some(BlockEntityWire {
                packed_xz: (((bpos.x & 15) << 4) | (bpos.z & 15)) as u8,
                y: i16::try_from(bpos.y).ok()?,
                type_id: *kind,
                nbt,
            })
        })
        .collect()
}
