//! Saving: the world's side of it, capturing snapshots of its full chunks for the
//! [`SavePipeline`](super::save_pipeline::SavePipeline).

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::ProtoChunk;

use super::{Chunks, Snapshot, system};

impl Chunks {
    /// What is not on disk yet: chunks changed since the last save round started, chunks of
    /// the running round still to capture (`None`: no round runs), and bytes of saves waiting
    /// for the disk.
    pub fn save_state(&self) -> (usize, Option<usize>, usize) {
        (
            self.changed.len(),
            self.save.round_pending(),
            self.slots.store.backlog(),
        )
    }

    /// Reports the chunks handed to storage with changed blocks (`on`): those since the last
    /// call; `None` on the first call and while it is off. Off it costs nothing.
    pub fn track_saved(&mut self, on: bool) -> Option<Vec<ChunkPos>> {
        self.save.track_saved(on)
    }

    /// Keeps what an encode job could not turn into records: the stored record stays the last
    /// good one, so the change must not be forgotten. A loaded chunk is marked unsaved again; the
    /// snapshot of an unloaded one stays the version loads take and is saved again with the
    /// next save round.
    pub(super) fn keep_failed(&mut self, failed: Vec<Snapshot>, system: &mut system::ChunkSystem) {
        for snapshot in failed {
            let pos = snapshot.chunk.pos;
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                if snapshot.blocks {
                    holder.touch(pos, &mut self.changed);
                }
                if snapshot.entities {
                    holder.touch_entities(pos, &mut self.changed);
                }
                if snapshot.poi {
                    holder.touch_poi(pos, &mut self.changed);
                }
                continue;
            }
            if system.keep_failed(&snapshot, self) {
                continue;
            }
            self.save.keep_unloaded(snapshot);
        }
    }

    /// Takes the snapshot of a changed chunk for saving; `None` if it is unchanged or a job
    /// works on it (it is then saved in the next round).
    pub(super) fn capture(
        &mut self,
        pos: ChunkPos,
        system: &mut system::ChunkSystem,
    ) -> Option<Snapshot> {
        self.light_left &= !self.relight.is_empty() || !system.relighting.is_empty();
        let mut snapshot = self.capture_as_it_is(pos, system)?;
        if self.light_left && snapshot.blocks && system.relight_reaches(pos, &self.relight) {
            // Its sections are shared: the copy is small.
            let mut unlit = ProtoChunk::clone(&snapshot.chunk);
            unlit.light_on = false;
            snapshot.chunk = Arc::new(unlit);
            // Saved again with its light, if the world goes on.
            system.note_unsaved(pos, self);
        }
        Some(snapshot)
    }

    fn capture_as_it_is(
        &mut self,
        pos: ChunkPos,
        system: &mut system::ChunkSystem,
    ) -> Option<Snapshot> {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            let mut requeue = false;
            let snapshot = system.capture(pos, &mut requeue);
            if requeue {
                self.changed.push(pos);
            }
            return snapshot;
        };
        if !holder.unsaved() {
            return None;
        }
        let chunk = holder.chunk.as_mut()?;
        // A dense chunk is packed by its encode job ([`super::save_pipeline::packed`]), not
        // on the tick.
        let blocks = std::mem::take(&mut holder.dirty);
        let entities = std::mem::take(&mut holder.entities_dirty)
            && (holder.entities_stored || !chunk.entities.is_empty());
        if entities {
            holder.entities_stored = !chunk.entities.is_empty();
        }
        let poi = std::mem::take(&mut holder.poi_dirty);
        if blocks {
            let chunk = Arc::make_mut(chunk);
            chunk.inhabited_time = chunk
                .inhabited_time
                .saturating_add(std::mem::take(&mut holder.inhabited));
            // Until promotion the chunk itself still owns the stored ticks.
            if !holder.unpromoted {
                chunk.block_ticks = self.block_ticks.pack(pos, self.game_time);
                chunk.fluid_ticks = self.fluid_ticks.pack(pos, self.game_time);
            }
            chunk.last_update = self.game_time;
        }
        Some(Snapshot {
            chunk: Arc::clone(chunk),
            blocks,
            entities,
            poi,
        })
    }
}

/// A loaded chunk lit again is saved with its stored status
/// ([`system::ProtoHolder::relit_from`]) until it reaches it again, like Vanilla, which keeps the
/// status and only lights it again. Until its light step ran, that is with its stored light
/// ([`system::ProtoHolder::stored_light`]).
pub(super) fn keep_stored(chunk: &mut Arc<ProtoChunk>, holder: &system::ProtoHolder) {
    if let Some(stored) = holder.relit_from
        && stored > chunk.status
    {
        let chunk = Arc::make_mut(chunk);
        chunk.status = stored;
        if let Some(light) = &holder.stored_light {
            chunk.chunk.light_mut().clone_from(light);
        }
    }
}
