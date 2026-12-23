//! Read tracking and synchronous loads.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

/// Most chunks at once a wait puts before all other work ([`system::ChunkSystem::want`]).
const MAX_WANTED: usize = 32;

/// How long a wait for wanted steps finds nothing to run before its thread also runs other
/// jobs: longer than a worker takes for a step.
const OTHER_JOBS_AFTER: Duration = Duration::from_millis(20);

/// After this many other jobs one by one ([`OTHER_JOBS_AFTER`] apart, so about half a second)
/// a wait for wanted steps becomes one for all jobs: whatever the chunk still waits for, it is
/// among them.
const MAX_OTHER_JOBS: usize = 25;

impl Chunks {
    /// Whether a chunk is accessible as a full chunk (ticket level up to full).
    #[inline]
    pub(super) fn is_full_at(&self, pos: ChunkPos) -> bool {
        self.holders
            .get(&pos)
            .is_some_and(|h| h.level <= FULL_LEVEL && !h.unpromoted)
    }

    /// A read of an accessible chunk on the world thread (`ServerChunkCache.getChunk`): it
    /// keeps the chunk's `unknown` ticket for the next purge. Free once every ticket was read.
    #[inline]
    pub(super) fn note_read(&self, pos: ChunkPos) {
        if !self.reads_are_pure() {
            self.mark_read(pos);
        }
    }

    /// [`Self::note_read`] while a ticket was not read yet. Out of line: block reads are hot
    /// and almost never get here. Any thread may call it; the result does not depend on the
    /// order.
    #[cold]
    #[inline(never)]
    pub(super) fn mark_read(&self, pos: ChunkPos) {
        if let Some((_, read)) = self.unknown.get(&pos)
            && !read.load(Ordering::Relaxed)
            && !read.swap(true, Ordering::Relaxed)
        {
            self.unread.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Whether reads through `&self` have no side effects right now: every `unknown` ticket of
    /// a synchronous load was read since the last purge (or none exists), so another read
    /// changes nothing. Code that skips reads it knows the answer of (memos, palette checks)
    /// only does so then. Reads that merely run on other threads or in another order need no
    /// check: they keep the tickets exactly like the serial reads ([`Chunks::unknown`]).
    #[inline]
    pub fn reads_are_pure(&self) -> bool {
        // The plain check first: block reads without tickets stay as cheap as before (#427).
        self.unknown.is_empty() || self.unread.load(Ordering::Relaxed) == 0
    }

    /// What [`Chunks::block`] at every one of `positions` does besides reading: it keeps the
    /// `unknown` tickets of their chunks (nothing while reads are pure). With `accessible_only`
    /// only the positions in accessible chunks count, like reads behind an `isLoaded` check. A
    /// caller that knows what the blocks are (from section palettes) skips the reads and keeps
    /// their effects (#422).
    pub fn note_reads(&self, positions: impl IntoIterator<Item = BlockPos>, accessible_only: bool) {
        let pure = self.reads_are_pure();
        let mut last = None;
        for pos in positions {
            let chunk = pos.chunk();
            if last == Some(chunk) {
                continue;
            }
            last = Some(chunk);
            if pure {
                self.holders.stamp_chunk(chunk, accessible_only);
                continue;
            }
            if accessible_only && !self.is_accessible(chunk) {
                continue;
            }
            if let Some(holder) = self.holders.get(&chunk)
                && holder.level <= FULL_LEVEL
            {
                self.holders.stamp(holder);
                self.mark_read(chunk);
            }
        }
    }

    /// [`Chunks::note_reads`] of every position in the box from `min` to `max` (inclusive):
    /// one check per chunk instead of one per position.
    pub fn note_box_reads(&self, min: BlockPos, max: BlockPos, accessible_only: bool) {
        if min.x > max.x || min.y > max.y || min.z > max.z {
            return;
        }
        let pure = self.reads_are_pure();
        for cx in min.x >> 4..=max.x >> 4 {
            for cz in min.z >> 4..=max.z >> 4 {
                let chunk = ChunkPos::new(cx, cz);
                if pure {
                    self.holders.stamp_chunk(chunk, accessible_only);
                    continue;
                }
                if accessible_only && !self.is_accessible(chunk) {
                    continue;
                }
                if let Some(holder) = self.holders.get(&chunk)
                    && holder.level <= FULL_LEVEL
                {
                    self.holders.stamp(holder);
                    self.mark_read(chunk);
                }
            }
        }
    }

    /// Whether a chunk is accessible as a full chunk, without touching a ticket.
    pub fn is_full(&self, pos: ChunkPos) -> bool {
        self.is_full_at(pos)
    }

    /// Whether this chunk or a dependency it needs to become full is currently
    /// refused on load. A previous refusal of an unloaded holder does not count.
    #[inline]
    pub fn blocked_by_refusal(&self, pos: ChunkPos) -> bool {
        self.system
            .as_ref()
            .is_some_and(|s| s.blocked_by_refusal(pos))
    }

    /// `ServerChunkCache.getChunkNow(x, z) != null`: whether the chunk is accessible. It
    /// touches no ticket; that it puts the chunk into Vanilla's chunk cache is not modelled
    /// ([`Chunks::unknown`]).
    pub fn chunk_now(&self, pos: ChunkPos) -> bool {
        self.is_full_at(pos)
    }

    /// `ServerChunkCache.getChunk(x, z, FULL, true)` on the world thread, as `getBlockState`
    /// and `setBlock` call it: a chunk that is not accessible gets an `unknown` ticket at
    /// level 33 (timeout 1 tick, [`Chunks::purge_stale_tickets`]) and is loaded or generated
    /// while the world thread waits (`managedBlock`). Returns whether it had to wait; the
    /// chunks that became live are in [`Chunks::take_promoted`].
    ///
    /// Every load that has to wait blocks the tick; it is counted in
    /// [`Chunks::sync_loads`] (see `docs/architecture/world-access.md` for where it is
    /// allowed).
    #[inline]
    pub fn load_now(&mut self, pos: ChunkPos) -> bool {
        if let Some(holder) = self.holders.get(&pos)
            && holder.level <= FULL_LEVEL
        {
            self.holders.stamp(holder);
            self.note_read(pos);
            return false;
        }
        let started = soulshale_platform::time::now();
        self.load_blocking(pos);
        let waited = started.elapsed();
        self.sync_loads.count += 1;
        self.sync_loads.waited += waited;
        log::debug!(
            "Synchronous load of chunk {}, {} in {} blocked the tick for {:.1} ms",
            pos.x,
            pos.z,
            self.info.dimension,
            waited.as_secs_f64() * 1000.0
        );
        true
    }

    /// The synchronous loads that blocked the tick since the world started.
    pub fn sync_loads(&self) -> SyncLoads {
        self.sync_loads
    }

    /// The light updates after block changes since the world started.
    pub fn relights(&self) -> Relights {
        self.system
            .as_ref()
            .map_or_else(Relights::default, |s| s.relights())
    }

    /// The chunk work done for nothing since the world started.
    pub fn waste(&self) -> ChunkWaste {
        let mut waste = self.waste;
        if let Some(system) = self.system.as_ref() {
            waste.add(system.waste());
        }
        waste
    }

    /// Whether this world is prepared on its own thread while the others tick (a world created
    /// at runtime searching its spawn): its waits for loads no longer tell the executor that a
    /// tick waits, so on scarce CPUs its jobs keep running between ticks only.
    pub fn set_off_tick(&mut self, off_tick: bool) {
        self.off_tick = off_tick;
    }

    /// Whether synchronous loads from now on count as in the coming or current tick before its
    /// entity manager ran ([`VisibilityChange::in_tick`]): set at the end of the world tick
    /// ([`Chunks::end_tick`]; the server's tasks between ticks belong to the next tick, whose
    /// end the entity deserialization waits for), cleared when the entity manager ran. Loads
    /// after the entity manager in the same tick are added by the next tick's.
    pub fn set_sync_loads_in_tick(&mut self, in_tick: bool) {
        self.sync_loads_in_tick = in_tick;
    }

    #[cold]
    pub(super) fn load_blocking(&mut self, pos: ChunkPos) {
        // A new ticket counts as read (its ticks left start at 1).
        if self.unknown.contains_key(&pos) {
            self.mark_read(pos);
        } else {
            let id = self.insert_ticket(pos, FULL_LEVEL, TicketShape::Square);
            self.unknown.insert(pos, (id, AtomicBool::new(true)));
        }
        if !self.run_blocking(true, &[pos], |c, _| c.is_full_at(pos)) {
            log::error!(
                "Couldn't load chunk {}, {} in {} synchronously",
                pos.x,
                pos.z,
                self.info.dimension
            );
        }
    }

    /// Runs the chunk runtime on this thread until `done` (false if nothing can make progress
    /// any more), then applies the visibility changes. `get_chunk`: Vanilla's synchronous
    /// `getChunk` on the server thread, whose changes count as in the tick while
    /// [`Chunks::set_sync_loads_in_tick`] says so ([`VisibilityChange::in_tick`]).
    ///
    /// The steps the chunks `wanted` need go first and the other jobs wait
    /// ([`system::ChunkSystem::want`]); with none (or more than [`MAX_WANTED`]) all jobs run in
    /// their usual order.
    #[cold]
    pub(super) fn run_blocking(
        &mut self,
        get_chunk: bool,
        wanted: &[ChunkPos],
        done: impl Fn(&Self, &system::ChunkSystem) -> bool,
    ) -> bool {
        let tell = !self.off_tick;
        let wanted = if wanted.len() > MAX_WANTED {
            &[]
        } else {
            wanted
        };
        let mut jobs = if wanted.is_empty() {
            Jobs::Any
        } else {
            Jobs::Wanted
        };
        let done = self
            .with_system(|system, world| {
                // What waits for the next tick is wanted now.
                system.release_waiting(world);
                if tell {
                    world.slots.executor.blocked(true, jobs);
                }
                let done = world.block_on(system, tell, wanted, &mut jobs, done);
                system.want_nothing();
                if tell {
                    world.slots.executor.blocked(false, jobs);
                }
                done
            })
            .unwrap_or(false);
        self.check_visibility(get_chunk && self.sync_loads_in_tick && !self.off_tick);
        done
    }

    /// The loop of [`Chunks::run_blocking`]. `jobs`: what the executor was told this thread
    /// waits for.
    fn block_on(
        &mut self,
        system: &mut system::ChunkSystem,
        tell: bool,
        wanted: &[ChunkPos],
        jobs: &mut Jobs,
        done: impl Fn(&Self, &system::ChunkSystem) -> bool,
    ) -> bool {
        let mut last_progress = soulshale_platform::time::now();
        let mut waiting = None;
        let mut told = wanted.is_empty();
        let mut others = 0;
        loop {
            let mut progress = self.drain_done(system);
            self.apply_level_changes(system);
            if done(self, system) {
                return true;
            }
            if !told {
                told = true;
                for &pos in wanted {
                    system.want(pos, 0, self);
                }
            }
            progress |= system.dispatch(self);
            // A blocked check may add a generation ticket: its level changes come first.
            if progress || !self.level_changes.is_empty() {
                last_progress = soulshale_platform::time::now();
                continue;
            }
            if !system.may_progress() {
                return false;
            }
            // The tick waits anyway: it runs a queued job itself rather than waiting for a
            // worker (lower priority, maybe without a core on a busy machine).
            if tell && self.slots.executor.help(*jobs) {
                last_progress = soulshale_platform::time::now();
                continue;
            }
            // Workers run the last wanted jobs and get the cores for them. Should the chunk
            // need another job after all, this thread starts on the rest, soon with the helpers.
            if tell
                && *jobs == Jobs::Wanted
                && last_progress.elapsed() > OTHER_JOBS_AFTER
                && self.slots.executor.help_alone()
            {
                last_progress = soulshale_platform::time::now();
                others += 1;
                if others == MAX_OTHER_JOBS {
                    self.slots.executor.blocked(true, Jobs::Any);
                    self.slots.executor.blocked(false, Jobs::Wanted);
                    *jobs = Jobs::Any;
                }
                continue;
            }
            // A job that never reports back (lost, or held by a thread that waits for this
            // one) must not hang the thread until the watchdog ends the server.
            if last_progress.elapsed() > self.stall_limit {
                log::error!(
                    "A synchronous chunk load in {} made no progress for {} s ({} chunk jobs \
                     in flight, none of them finished or queued to run here); it gives up",
                    self.info.dimension,
                    self.stall_limit.as_secs(),
                    system.in_flight
                );
                return false;
            }
            // An owner's wait: it declines the generators it waits for (H).
            waiting
                .get_or_insert_with(|| {
                    soulshale_handover::PollingWait::for_jobs(
                        soulshale_handover::Wait::ChunkLoad,
                        super::jobs_key(&self.slots),
                    )
                })
                .serve();
            match self
                .done_rx
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(Duration::from_millis(1))
            {
                Ok(job) => {
                    self.apply_done(job, system);
                    last_progress = soulshale_platform::time::now();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}
