//! Block access, block changes, post-processing and light changes.
#![allow(
    clippy::cast_possible_truncation,
    reason = "section-relative coordinates are below 16"
)]

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;
use soulshale_base::SectionPos;
use soulshale_chunk::SectionWrite;

impl Chunks {
    /// A full chunk.
    #[inline]
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Arc<ProtoChunk>> {
        self.holders.get(&pos).and_then(|h| h.chunk.as_ref())
    }

    /// Prefetch hint ahead of a loop over chunks, in stages a few chunks apart: stage 0 starts
    /// loading the chunk (its holder is read now), stage 1 its list of sections, stage 2 the
    /// sections that may tick randomly; stage 3 (natural spawning) the whole list of sections
    /// and the `WORLD_SURFACE` heightmap. No effect on anything but the caches.
    #[inline]
    pub fn prefetch(&self, pos: ChunkPos, stage: u8) {
        let Some(c) = self.holders.get(&pos).and_then(|h| h.chunk.live()) else {
            return;
        };
        match stage {
            0 => soulshale_base::prefetch::read(&raw const c.chunk),
            1 => c.chunk.prefetch_sections(),
            2 => c.chunk.prefetch_ticking_sections(),
            _ => c
                .chunk
                .prefetch_sections_and(soulshale_chunk::heightmap::HeightmapKind::WorldSurface),
        }
    }

    /// `ChunkAccess.getInhabitedTime` of a full chunk.
    pub fn inhabited_time(&self, pos: ChunkPos) -> Option<i64> {
        let holder = self.holders.get(&pos)?;
        let chunk = holder.chunk.meta()?;
        Some(chunk.inhabited_time.saturating_add(holder.inhabited))
    }

    /// `ChunkAccess.incrementInhabitedTime` of a full chunk. Like Vanilla it does not mark the
    /// chunk unsaved.
    pub fn increment_inhabited_time(&mut self, pos: ChunkPos) {
        self.holders.add_inhabited(pos);
    }

    /// The block state at `pos`, `None` outside full chunks and the build height. This is
    /// the world thread's read (`getBlockState`): it keeps a synchronous load's `unknown`
    /// ticket alive. Reads that Vanilla does without tickets (collisions, path finding) use
    /// [`Chunks::view`]. Any thread may read through it ([`Chunks::unknown`]).
    #[inline(always)]
    pub fn block(&self, pos: BlockPos) -> Option<BlockStateId> {
        if self.reads_are_pure() {
            return self.holders.full_block::<true>(pos).map(|(state, _)| state);
        }
        self.tracked_block(pos)
    }

    /// [`Chunks::block`] while a ticket was not read yet: the cached section read of the
    /// untracked path, then the ticket (a spawn chunk's `unknown` ticket lives on while mobs
    /// read it, #422). A read outside the build height touches no chunk (`getBlockState`
    /// returns void air first).
    #[cold]
    #[inline(never)]
    pub(super) fn tracked_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        let (state, loaded_now) = self.holders.full_block::<true>(pos)?;
        if loaded_now {
            self.mark_read(pos.chunk());
        }
        Some(state)
    }

    /// [`Chunks::load_now`] and [`Chunks::block`] in one read: the block state at `pos` if
    /// its chunk needs no load (full, level up to full) and reads are pure, so both have no
    /// side effects; `None` otherwise (also outside the build height).
    #[inline]
    pub fn loaded_now_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        if !self.reads_are_pure() {
            return None;
        }
        match self.holders.full_block::<true>(pos) {
            Some((state, true)) => Some(state),
            _ => None,
        }
    }

    /// [`Chunks::block`] of every position in the box from `min` to `max` (inclusive), in X,
    /// then Z, then Y order (Y varies fastest), passed to `f`: one chunk lookup per chunk
    /// instead of one per block (collisions read boxes of blocks, which span several
    /// sections and chunks).
    pub fn blocks_in(&self, min: BlockPos, max: BlockPos, mut f: impl FnMut(Option<BlockStateId>)) {
        if !self.reads_are_pure() {
            for x in min.x..=max.x {
                for z in min.z..=max.z {
                    for y in min.y..=max.y {
                        f(self.tracked_block(BlockPos::new(x, y, z)));
                    }
                }
            }
            return;
        }
        full_blocks_in::<true>(&self.holders, min, max, f);
    }

    /// [`Chunks::block`] of an accessible chunk ([`Chunks::is_accessible`]) with one map
    /// lookup; `None` if the chunk is not accessible or `pos` is outside the build height.
    #[inline]
    pub fn accessible_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        let chunk_pos = pos.chunk();
        let holder = self.holders.get(&chunk_pos)?;
        if !holder.accessible {
            return None;
        }
        let chunk = holder.chunk.as_ref()?;
        if holder.level <= FULL_LEVEL {
            self.holders.stamp(holder);
            self.note_read(chunk_pos);
        }
        holders::chunk_block(&chunk.chunk, pos)
    }

    /// [`Chunks::accessible_block`] of all 4096 blocks of a section, in section index order
    /// `(y * 16 + z) * 16 + x`, with one map lookup: `false` (nothing written) if the chunk is
    /// not accessible or the section is outside the chunk's height.
    pub fn accessible_section(
        &self,
        chunk_pos: ChunkPos,
        section_y: i32,
        out: &mut [u16; 4096],
    ) -> bool {
        let Some(holder) = self.holders.get(&chunk_pos) else {
            return false;
        };
        if !holder.accessible {
            return false;
        }
        let Some(chunk) = holder.chunk.as_ref() else {
            return false;
        };
        let index = usize::try_from(section_y - (chunk.chunk.min_y() >> 4))
            .ok()
            .filter(|&i| i < chunk.chunk.section_count());
        let Some(index) = index else {
            return false;
        };
        if holder.level <= FULL_LEVEL {
            self.holders.stamp(holder);
            self.note_read(chunk_pos);
        }
        let section = chunk.chunk.section_blocks(index);
        if section.is_empty() {
            out.fill(soulshale_data::block::BlockState::AIR.0);
        } else {
            section.copy_to(out);
        }
        true
    }

    /// A number that changes whenever a chunk, a block or a chunk's level may have changed:
    /// reads of the full chunks give the same answers while it stays the same. Work done
    /// ahead against the blocks stays valid as long as it is unchanged.
    #[inline]
    pub fn change_epoch(&self) -> u64 {
        self.holders.epoch()
    }

    /// Test hook of the stream-identity check (`soulshale-test`): with `true` the change
    /// epoch stands still, so work done ahead counts as current even after changes; the check
    /// proves that its streams differ then.
    #[doc(hidden)]
    pub fn freeze_change_epoch(&mut self, frozen: bool) {
        self.holders.freeze_epoch(frozen);
    }

    /// The pure read view of the full chunks: reads without side effects, shareable with
    /// other threads while nothing writes.
    #[inline]
    pub fn view(&self) -> ChunkView<'_> {
        ChunkView {
            holders: &self.holders,
        }
    }

    /// Sets a block state in a full chunk like `LevelChunk.setBlockState` (heightmaps follow,
    /// light is recomputed after the tick). Returns the previous state, `None` if nothing
    /// changed or the chunk is not loaded. No neighbour or shape updates: those are gameplay.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockStateId) -> Option<BlockStateId> {
        let chunk_pos = pos.chunk();
        let (x, z) = ((pos.x & 15).cast_unsigned(), (pos.z & 15).cast_unsigned());
        let (map, epoch) = self.holders.map_mut_for_write();
        let holder = map.get_mut(&chunk_pos)?;
        let chunk = holder.chunk.as_mut()?;
        // The same block again neither copies a chunk a snapshot shares nor ends the epoch.
        if !chunk.chunk.block_changes(x, pos.y, z, state) {
            return None;
        }
        let carry = epoch.begin();
        let chunk = &mut Arc::make_mut(chunk).chunk;
        let old = chunk.replace_block(x, pos.y, z, state);
        if !chunk.is_dense()
            && let Some(section) = usize::try_from((pos.y >> 4) - chunk.min_section())
                .ok()
                .and_then(|i| chunk.sections().get(i))
        {
            carry.keep(chunk_pos, pos.y >> 4, section);
        }
        let old = old?;
        holder.touch(chunk_pos, &mut self.changed);
        self.block_changes.push(pos);
        if self.slots.light.changes_light(old, state) {
            self.relight.push(chunk_pos, pos);
        }
        Some(old)
    }

    /// [`Self::set_block`] for many blocks of one section of a full chunk, with one chunk
    /// lookup (batch edits): `new(index)` gives the state for section index
    /// `(y * 16 + z) * 16 + x` or `None` to keep the block. `write` holds what changed. The
    /// number of blocks that changed; `None` if the chunk is not loaded full.
    pub fn set_section_blocks(
        &mut self,
        section: SectionPos,
        new: impl FnMut(usize) -> Option<BlockStateId>,
        write: &mut SectionWrite,
    ) -> Option<usize> {
        let pos = section.chunk();
        let chunk = &self.holders.get(&pos)?.chunk.as_ref()?.chunk;
        let index = usize::try_from(section.y - chunk.min_section())
            .ok()
            .filter(|&index| index < chunk.section_count());
        // A write that changes nothing leaves the chunk and the epoch as they are.
        let count = index.map_or(0, |index| chunk.compare_section(index, new, write));
        if count == 0 {
            return Some(0);
        }
        let holder = self.holders.map_mut().get_mut(&pos)?;
        Arc::make_mut(holder.chunk.as_mut()?)
            .chunk
            .apply_section(write);
        holder.touch(pos, &mut self.changed);
        if write.is_bulk() {
            self.block_changes
                .push_section(section, write.changed().clone());
        } else {
            for block in write.changed().positions(section) {
                self.block_changes.push(block);
            }
        }
        // Edits mostly change runs of blocks alike.
        let mut last = None;
        let mut relight = write.changed().clone();
        let mut left = count;
        for (index, old, new) in write.changes() {
            let changes_light = match last {
                Some((states, known)) if states == (old, new) => known,
                _ => self.slots.light.changes_light(old, new),
            };
            last = Some(((old, new), changes_light));
            if !changes_light {
                relight.remove(index);
                left -= 1;
            }
        }
        self.relight.add_section(section, &relight, left);
        Some(count)
    }

    /// The end of the block changes recorded since the last [`Self::take_block_changes`].
    pub fn block_change_mark(&self) -> BlockChangeMark {
        self.block_changes.mark()
    }

    /// The block changes recorded after `mark` (see [`Self::block_change_mark`]), without
    /// taking them.
    pub fn block_changes_since(
        &self,
        mark: BlockChangeMark,
    ) -> impl Iterator<Item = BlockPos> + '_ {
        self.block_changes.since(mark)
    }

    /// Blocks changed since the last call, in change order (for block update packets), in
    /// place of what `out` holds.
    pub fn take_block_changes(&mut self, out: &mut BlockChanges) {
        out.clear();
        std::mem::swap(out, &mut self.block_changes);
    }

    /// Live chunks whose post-processing marks can be handled now, with the marks; the marks
    /// are removed from the chunks. Vanilla runs `LevelChunk.postProcessGeneration` in
    /// `ChunkMap.prepareTickingChunk`: only once the chunk's level reaches block ticking and
    /// its 3 × 3 area is full. A full chunk at the border of the loaded area (level 33) keeps
    /// its marks even if its neighbours are loaded full, and generation's water does not flow
    /// nor do its leaves schedule ticks before it ticks.
    pub fn take_post_processing(&mut self, out: &mut Vec<(ChunkPos, Vec<BlockPos>)>) {
        if self.defer_ticking {
            return;
        }
        let mut index = 0;
        while index < self.post_process.len() {
            let (pos, hint) = self.post_process[index];
            match self.holders.get(&pos) {
                None => {
                    self.post_process.swap_remove(index);
                    continue;
                }
                Some(h) if h.level > BLOCK_TICKING_LEVEL => {
                    index += 1;
                    continue;
                }
                Some(_) => {}
            }
            let at =
                |i: u8| ChunkPos::new(pos.x + i32::from(i % 3) - 1, pos.z + i32::from(i / 3) - 1);
            let not_full = if self.is_loaded_full(at(hint)) {
                (0..9).find(|&i| i != hint && !self.is_loaded_full(at(i)))
            } else {
                Some(hint)
            };
            if let Some(i) = not_full {
                self.post_process[index].1 = i;
                index += 1;
                continue;
            }
            // `UpgradeData` joins chests with those of the neighbours: their contents must be
            // live, or a half would keep the wrong ones.
            if self.meta(pos).is_some_and(|c| c.upgrade_pending)
                && (0..9).any(|i| !self.is_promoted(at(i)) || self.awaits_block_entities(at(i)))
            {
                index += 1;
                continue;
            }
            self.post_process.swap_remove(index);
            out.push((pos, self.take_marks(pos)));
        }
    }

    /// The post-processing marks of one of [`Chunks::ticking_starts`] (none if it has none),
    /// removed from the chunk.
    pub fn take_post_processing_of(&mut self, pos: ChunkPos) -> Vec<BlockPos> {
        let Some(index) = self.post_process.iter().position(|&(p, _)| p == pos) else {
            return Vec::new();
        };
        self.post_process.swap_remove(index);
        self.take_marks(pos)
    }

    fn take_marks(&mut self, pos: ChunkPos) -> Vec<BlockPos> {
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return Vec::new();
        };
        let Some(chunk) = holder.chunk.as_mut() else {
            return Vec::new();
        };
        let marks = std::mem::take(&mut Arc::make_mut(chunk).post_processing);
        holder.touch(pos, &mut self.changed);
        self.ready.changed(pos);
        marks
    }

    /// Changes a full chunk in place (`/fillbiome`'s `fillBiomesFromNoise`): the chunk is saved
    /// again and its cached packets are dropped. `None` if the chunk is not full.
    pub fn modify_chunk<R>(
        &mut self,
        pos: ChunkPos,
        f: impl FnOnce(&mut ProtoChunk) -> R,
    ) -> Option<R> {
        let holder = self.holders.map_mut().get_mut(&pos)?;
        let chunk = holder.chunk.as_mut()?;
        let result = f(Arc::make_mut(chunk));
        holder.dirty = true;
        // The packet cache drops chunks with block changes.
        self.block_changes
            .push(BlockPos::new(pos.x << 4, self.info.min_y, pos.z << 4));
        Some(result)
    }

    /// Chunks that passed the spawn step (were generated, not loaded) since the last call, for
    /// the mobs a fresh chunk starts with (`spawnMobsForChunkGeneration`).
    pub fn take_generated(&mut self, out: &mut Vec<ChunkPos>) {
        out.append(&mut self.generated);
    }

    /// Full chunks whose light changed since the last call (for light update packets).
    pub fn take_light_changes(&mut self, out: &mut Vec<(ChunkPos, LightChange)>) {
        out.extend(self.light_changes.drain());
    }

    /// The [`LightChange::stamp`] of a chunk's light change not taken yet, 0 without one: a
    /// chunk packet encoded now holds the light up to it.
    pub fn light_stamp(&self, pos: ChunkPos) -> u64 {
        self.light_changes
            .get(&pos)
            .map_or(0, |change| change.stamp)
    }

    /// Whether a light update still to be computed or applied may change the light of the chunk
    /// at `pos`.
    pub fn relight_reaches(&self, pos: ChunkPos) -> bool {
        self.system
            .as_ref()
            .is_some_and(|system| system.relight_reaches(pos, &self.relight))
    }

    /// Recomputes the light around changed chunks now and applies the results that are done:
    /// with an inline executor, all of them (scenario worlds observe settled light).
    pub fn flush_light(&mut self) {
        self.with_system(|system, world| {
            // Relights still to apply would hold back new ones of the same centres.
            world.drain_done(system);
            system.start_relights(world);
            world.drain_done(system);
        });
    }

    /// Starts the light recomputation around the chunks changed in a tick, at its end: the
    /// results are applied between ticks ([`Chunks::pump`]) or by the next [`Chunks::tick`],
    /// so the next tick sees the new light. Vanilla's light thread works the same way: the tick
    /// loop starts it while it waits for the next tick (`ServerChunkCache.pollTask`).
    ///
    /// Synchronous loads from now on count as in the next tick
    /// ([`Chunks::set_sync_loads_in_tick`]).
    pub fn end_tick(&mut self) {
        self.sync_loads_in_tick = true;
        self.with_system(system::ChunkSystem::start_relights);
    }
}
