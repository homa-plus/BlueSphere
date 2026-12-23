//! A chunk's block entities for a reader on another thread: the owner copies them, the reader
//! turns them into their saved form.

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::BlockEntityData;
use soulshale_nbt::{Compound, Tag};
use soulshale_world::chunks::ChunkCapture;

use super::{BlockEntity, modelled, save};
use crate::level::Level;

/// The record of a block entity's saved data; `None` (logged) if it cannot be written.
pub(super) fn record(pos: BlockPos, nbt: &Compound) -> Option<BlockEntityData> {
    let mut bytes = Vec::new();
    if let Err(e) = soulshale_nbt::write::write_stored_compound(nbt, &mut bytes) {
        log::error!(
            "Cannot save the block entity {:?} at {pos:?}: {e}",
            nbt.get("id")
        );
        return None;
    }
    let kind = match nbt.get("id") {
        Some(Tag::String(id)) => soulshale_data::registry::BLOCK_ENTITY_TYPE.id(id),
        _ => None,
    };
    Some(BlockEntityData {
        pos,
        kind,
        nbt: bytes.into(),
    })
}

impl Level {
    /// The stored block entities of a live chunk that have no live one but still belong to
    /// their block.
    pub(super) fn stored_only(&self, chunk: ChunkPos) -> Option<Vec<BlockEntityData>> {
        let stored = self.chunks.stored_block_entities(chunk)?;
        // Not loaded into the level yet: the stored ones are still the current ones.
        let waiting = self.chunks.awaits_block_entities(chunk);
        Some(
            stored
                .iter()
                .filter(|data| {
                    let state = self.block(data.pos);
                    data.kind == Some(state.block().info().block_entity)
                        && (!modelled(state)
                            || waiting && self.block_entities.get(data.pos).is_none())
                })
                .cloned()
                .collect(),
        )
    }

    /// [`Chunks::capture_for_reader`] with the block entities a live chunk has now: copied
    /// here, saved where the capture is completed. Nothing is written back, so the chunk's
    /// save state stays as it is.
    ///
    /// [`Chunks::capture_for_reader`]: soulshale_world::chunks::Chunks::capture_for_reader
    pub fn capture_for_reader(&self, chunk: ChunkPos) -> ChunkCapture {
        let mut capture = self.chunks.capture_for_reader(chunk);
        let ChunkCapture::Live(live) = &mut capture else {
            return capture;
        };
        let Some(mut list) = self.stored_only(chunk) else {
            return capture;
        };
        let mut copies = Vec::new();
        for (pos, entity) in self.block_entities.in_chunk(chunk) {
            let state = self.block(pos);
            // Their saved data names entities of the level.
            if let BlockEntity::SculkSensor(_) | BlockEntity::SculkShrieker(_) = entity {
                let mut nbt = save(entity, state, pos);
                self.listener_uuids(entity, &mut nbt);
                self.block_entities.add_kept(pos, &mut nbt);
                list.extend(record(pos, &nbt));
                continue;
            }
            let kept = self.block_entities.entry(pos).and_then(|e| e.kept.clone());
            copies.push((pos, state, entity.clone(), kept));
        }
        live.set_block_entities(Box::new(move || {
            for (pos, state, entity, kept) in copies {
                let mut nbt = save(&entity, state, pos);
                if let Some(kept) = kept {
                    kept.add_to(&mut nbt);
                }
                list.extend(record(pos, &nbt));
            }
            list
        }));
        capture
    }
}
