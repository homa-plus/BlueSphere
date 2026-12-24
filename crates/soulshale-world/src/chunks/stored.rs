//! Stored entity, POI and block entity data, unloading and the light kept across unloads.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

impl Chunks {
    /// Live chunks due for possible removal in the next [`Chunks::tick`] (the
    /// game writes their block entities back first).
    pub fn unloading_next_tick(&self, out: &mut Vec<ChunkPos>) {
        if self.no_save {
            return;
        }
        let next = self.tick + 1;
        out.extend(self.unload_candidates.iter().copied().filter(|pos| {
            self.holders.get(pos).is_some_and(|holder| {
                holder.level > MAX_LEVEL && holder.unload_at.is_some_and(|at| at <= next)
            })
        }));
    }

    /// The stored block entities of a live chunk, for the game to write its live block
    /// entities back; the chunk counts as changed.
    pub fn block_entities_mut(
        &mut self,
        pos: ChunkPos,
    ) -> Option<&mut Vec<soulshale_chunk::slots::BlockEntityData>> {
        let holder = self.holders.map_mut().get_mut(&pos)?;
        holder.touch(pos, &mut self.changed);
        Some(&mut holder.chunk.meta_mut()?.block_entities)
    }

    /// Whether the stored block entities of a full chunk are pending
    /// ([`ProtoChunk::block_entities_pending`]); they are not from now on (the game creates
    /// them as the chunk goes live, Vanilla's `postProcessGeneration`).
    pub fn take_block_entities_pending(&mut self, pos: ChunkPos) -> bool {
        if !self.meta(pos).is_some_and(|c| c.block_entities_pending) {
            return false;
        }
        if let Some(c) = self
            .holders
            .map_mut()
            .get_mut(&pos)
            .and_then(|h| h.chunk.meta_mut())
        {
            c.block_entities_pending = false;
        }
        true
    }

    /// The stored entities of a full chunk ([`ProtoChunk::entities`]): what it was loaded
    /// with, or what the game last wrote back.
    pub fn stored_entities(&self, pos: ChunkPos) -> &[Arc<[u8]>] {
        self.meta(pos).map_or(&[], |c| &c.entities[..])
    }

    /// The stored block entities of a full chunk that went live ([`ProtoChunk::block_entities`]).
    pub fn stored_block_entities(
        &self,
        pos: ChunkPos,
    ) -> Option<&[soulshale_chunk::slots::BlockEntityData]> {
        // A chunk that did not go live keeps its stored block entities as they are.
        if !self.is_promoted(pos) {
            return None;
        }
        self.meta(pos).map(|c| &c.block_entities[..])
    }

    /// A full chunk for reading its biomes, entities, POI and block entities: a cold chunk stays
    /// packed (its blocks, light and heightmaps must not be read).
    pub fn biome_chunk(&self, pos: ChunkPos) -> Option<&ProtoChunk> {
        self.meta(pos)
    }

    /// A loaded chunk at `StructureStarts` or later, full or not, for reading its stored
    /// structure data ([`ProtoChunk::extra`]) without unpacking: Vanilla reads starts with
    /// `getChunk(x, z, STRUCTURE_STARTS)`, which the chunks around full ones (up to 11 away)
    /// already are.
    pub fn structure_chunk(&self, pos: ChunkPos) -> Option<&ProtoChunk> {
        match self.holders.get(&pos) {
            Some(holder) => holder.chunk.meta(),
            None => self.system.as_ref()?.structure_chunk(pos),
        }
    }

    /// Whether a loaded full chunk went live ([`Chunks::take_promoted`]): a stored full chunk
    /// whose level asks for less waits for its level ([`Holder::unpromoted`]).
    pub fn is_promoted(&self, pos: ChunkPos) -> bool {
        self.holders.get(&pos).is_some_and(|h| !h.unpromoted)
    }

    /// Whether the chunk is loaded and full, whatever its level ([`Chunks::chunk`] is
    /// `Some`), without unpacking a cold chunk.
    pub fn is_loaded_full(&self, pos: ChunkPos) -> bool {
        self.holders.contains_key(&pos)
    }

    /// Whether a full chunk can go to clients. Vanilla sends a chunk once it ticks
    /// (`ChunkMap.prepareTickingChunk` -> `onChunkReadyToSend`): its 3 x 3 area is full and
    /// its post-processing ran, so the light its neighbours' light steps bring into it and the
    /// blocks post-processing changes are in the chunk packet instead of following it as
    /// light and block updates.
    pub fn is_ready_to_send(&self, pos: ChunkPos) -> bool {
        self.meta(pos)
            .is_some_and(|c| c.post_processing.is_empty() && !c.upgrade_pending)
            && neighbours_full(&self.holders, pos)
    }

    /// Whether no light step of a neighbour of `pos` is still to come: each neighbour is
    /// full, lit, or its level asks for no light step. Until then a neighbour's light step
    /// may still change the chunk's light.
    pub fn neighbours_lit(&self, pos: ChunkPos) -> bool {
        (-1..=1).all(|dz| {
            (-1..=1).all(|dx| {
                let at = ChunkPos::new(pos.x + dx, pos.z + dz);
                (dx == 0 && dz == 0)
                    || self.holders.contains_key(&at)
                    || self.system.as_ref().is_none_or(|s| s.light_settled(at))
            })
        })
    }

    /// A full chunk for reading anything but its blocks, light and heightmaps (`chunk`): a
    /// cold chunk stays packed.
    pub(super) fn meta(&self, pos: ChunkPos) -> Option<&ProtoChunk> {
        self.holders.get(&pos).and_then(|h| h.chunk.meta())
    }

    /// The stored POI of a full chunk ([`ProtoChunk::poi`]).
    pub fn stored_poi(&self, pos: ChunkPos) -> Option<&Arc<[u8]>> {
        self.meta(pos).and_then(|c| c.poi.as_ref())
    }

    /// Replaces the stored POI of a full chunk (the game writes its POI back before saving and
    /// unloading); the chunk's POI count as changed if they differ.
    pub fn set_stored_poi(&mut self, pos: ChunkPos, poi: Option<Arc<[u8]>>) {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        if holder.chunk.meta().is_none_or(|c| c.poi == poi) {
            return;
        }
        let Some(chunk) = holder.chunk.meta_mut() else {
            return;
        };
        chunk.poi = poi;
        holder.touch_poi(pos, &mut self.changed);
    }

    /// Replaces the stored entities of a full chunk (the game writes its live entities back
    /// before saving and unloading); the chunk's entities count as changed if they differ or
    /// were upgraded when the chunk loaded (Vanilla's `storeChunkSections` writes the record
    /// of every chunk whose entities it loaded).
    pub fn set_stored_entities(&mut self, pos: ChunkPos, entities: Vec<Arc<[u8]>>) {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        let upgraded = std::mem::take(&mut holder.entities_upgraded);
        if !upgraded && holder.chunk.meta().is_none_or(|c| c.entities == entities) {
            return;
        }
        let Some(chunk) = holder.chunk.meta_mut() else {
            return;
        };
        chunk.entities = entities;
        holder.touch_entities(pos, &mut self.changed);
    }

    /// Replaces the rest of the stored data of a full chunk ([`ProtoChunk::extra`]); the chunk
    /// counts as changed.
    pub fn set_stored_extra(&mut self, pos: ChunkPos, extra: Option<Arc<[u8]>>) {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        let Some(chunk) = holder.chunk.meta_mut() else {
            return;
        };
        chunk.extra = extra;
        holder.touch(pos, &mut self.changed);
    }

    /// The stored tags of a full chunk whose `UpgradeData` is still to be worked out
    /// ([`ProtoChunk::upgrade_pending`]); from now on it is not. The caller stores the tags
    /// without it ([`Self::set_stored_extra`]).
    pub fn take_upgrade_pending(&mut self, pos: ChunkPos) -> Option<Arc<[u8]>> {
        if !self.meta(pos)?.upgrade_pending {
            return None;
        }
        let chunk = self.holders.map_mut().get_mut(&pos)?.chunk.meta_mut()?;
        chunk.upgrade_pending = false;
        let extra = chunk.extra.clone();
        self.ready.changed(pos);
        extra
    }

    /// Sets `noSave` (`/save-off`): while set, chunks no ticket needs stay loaded instead of
    /// being saved and unloaded (`ChunkMap.tick` skips `processUnloads`).
    pub fn set_no_save(&mut self, no_save: bool) {
        self.no_save = no_save;
    }

    pub(super) fn ready_to_unload(
        &self,
        system: &system::ChunkSystem,
    ) -> Option<(bool, Vec<ChunkPos>)> {
        if self.no_save {
            return None;
        }
        // Above the backlog limit changed chunks stay loaded until the IO threads caught up.
        let save_allowed = self.slots.store.backlog() <= self.settings.save.max_backlog;
        let mut ready = Vec::new();
        for &pos in &self.unload_candidates {
            if self.may_unload(system, save_allowed, pos) {
                ready.push(pos);
            }
        }
        Some((save_allowed, ready))
    }

    /// Whether the full chunk `pos` unloads now: no ticket needs it, its time came and its
    /// light is the light of its blocks.
    pub(super) fn may_unload(
        &self,
        system: &system::ChunkSystem,
        save_allowed: bool,
        pos: ChunkPos,
    ) -> bool {
        self.holders.get(&pos).is_some_and(|holder| {
            holder.level > MAX_LEVEL
                && holder.unload_at.is_some_and(|at| at <= self.tick)
                && (save_allowed || !holder.unsaved())
        }) && !system.relight_reaches(pos, &self.relight)
    }

    /// Whether the unload of a chunk is still to be told to the game: it went live, was not told
    /// since it was last accessible ([`Chunks::note_unload_told`]), and nothing needs it again (a
    /// handler of another chunk's unload can load it).
    pub fn unload_untold(&self, pos: ChunkPos) -> bool {
        self.holders
            .get(&pos)
            .is_some_and(|h| !h.unpromoted && !h.unload_told && h.level > MAX_LEVEL)
    }

    /// The game told the unload of a chunk. A chunk whose unload then waits (its handlers
    /// changed blocks, so its light is computed again) is not told a second time.
    pub fn note_unload_told(&mut self, pos: ChunkPos) {
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.unload_told = true;
        }
    }

    /// Makes a full chunk that is loaded but no longer accessible readable and writable like
    /// one at the border of the loaded area, for the handlers of an event about its unload. It
    /// stays so until it closes, also while they load chunks beside it.
    /// Returns the level to give back to [`Chunks::close_hidden`]; `None` (and no change) for a
    /// chunk that is accessible, did not go live or is not loaded.
    pub fn open_hidden(&mut self, pos: ChunkPos) -> Option<u8> {
        if self.is_accessible(pos) {
            return None;
        }
        let holder = self.holders.map_mut().get_mut(&pos)?;
        if holder.unpromoted || holder.level <= FULL_LEVEL {
            return None;
        }
        let level = std::mem::replace(&mut holder.level, FULL_LEVEL);
        holder.accessible = true;
        self.visibility.insert(pos, visibility_of_level(FULL_LEVEL));
        self.opened.push(pos);
        Some(level)
    }

    /// Ends [`Chunks::open_hidden`]: the chunk is as its tickets say, also those the handlers
    /// added.
    pub fn close_hidden(&mut self, pos: ChunkPos, level: u8) {
        self.opened.retain(|&p| p != pos);
        self.visibility.remove(&pos);
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        holder.level = level;
        holder.accessible = false;
        self.with_system(|system, chunks| chunks.apply_level_change(pos, system));
    }

    pub(super) fn unload(
        &mut self,
        system: &mut system::ChunkSystem,
        save_allowed: bool,
        ready: Vec<ChunkPos>,
    ) {
        let now = self.tick;
        let mut save = Vec::new();
        for pos in ready {
            self.unload_candidates.remove(&pos);
            let Some(mut holder) = self.holders.remove(pos) else {
                continue;
            };
            self.ticking_epoch += 1;
            self.idle.unloaded += 1;
            system.note_unloaded(now, pos);
            if !holder.sent {
                self.waste.unloaded_unsent += 1;
            }
            if let Some(chunk) = holder.chunk.as_ref().cloned() {
                system.forget_unkept_light(&chunk, self);
            }
            if let Some(chunk) = holder.chunk.as_mut() {
                let blocks = self.block_ticks.remove_container(pos, self.game_time);
                let fluids = self.fluid_ticks.remove_container(pos, self.game_time);
                if holder.dirty {
                    let chunk = Arc::make_mut(chunk);
                    chunk.inhabited_time = chunk.inhabited_time.saturating_add(holder.inhabited);
                    if !holder.unpromoted {
                        chunk.block_ticks = blocks;
                        chunk.fluid_ticks = fluids;
                    }
                    chunk.last_update = self.game_time;
                }
                self.post_process.retain(|&(p, _)| p != pos);
                self.visibility_check.push(pos);
            }
            system.wake_waiters(pos, self);
            if holder.unsaved()
                && let Some(mut chunk) = holder.chunk.take()
            {
                // Storage sees packed blocks only.
                if chunk.chunk.is_dense() {
                    Arc::make_mut(&mut chunk).chunk.pack_blocks();
                }
                save.push(Snapshot {
                    entities: holder.entities_dirty
                        && (holder.entities_stored || !chunk.entities.is_empty()),
                    poi: holder.poi_dirty,
                    blocks: holder.dirty,
                    chunk,
                });
            }
            if let Slot::Live(chunk) = std::mem::take(&mut holder.chunk) {
                self.dead.chunk(chunk);
            }
        }
        self.idle.unloaded += system.unload(save_allowed, &mut save, self);
        // A pregeneration (or plugins' chunk requests) without players unloads chunks as fast
        // as it generates them and no generation step is awaited: encoded first, they never
        // pile up in memory behind it.
        let first =
            (self.pregen_hold.is_some() || self.requests_open) && self.player_centers.is_empty();
        self.save.submit_unloaded(&save, first);
    }
}
