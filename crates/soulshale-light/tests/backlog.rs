//! The light of an edit of hundreds of thousands of blocks: it is computed in several updates
//! that run at once, and a save that blocks its caller does not wait for all of it. In the end
//! the light is that of the blocks, however few or many of a section changed and whenever.

mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use soulshale_base::{BlockMask, BlockPos, ChunkPos, SectionPos};
use soulshale_chunk::SectionWrite;
use soulshale_chunk::light::{ChunkLight, LightNibbles};
use soulshale_chunk::slots::{
    ChunkStatus, ChunkStore, FlatGenerator, LightEngine, MemoryStore, Neighbours, ProtoChunk,
    WorldInfo,
};
use soulshale_data::block::ids;
use soulshale_light::BfsLightEngine;
use soulshale_storage::{AnvilCodec, Compression};
use soulshale_world::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, Jobs, TicketId};

/// The edited chunks, from 0, 0.
const X: i32 = 12;
const Z: i32 = 2;
/// The edited sections (y): 32768 blocks per chunk.
const SECTIONS: std::ops::Range<i32> = 0..8;

type Job = Box<dyn FnOnce() + Send>;

/// Runs a job when the test or a waiting owner does; those somebody waits for (the light of a
/// large edit) only when the test does, as if a busy host kept them from a core.
#[derive(Default)]
struct Busy {
    jobs: Mutex<VecDeque<Job>>,
    awaited: Mutex<VecDeque<Job>>,
}

impl Executor for Busy {
    fn spawn(&self, _: u32, job: Job) {
        self.jobs.lock().unwrap().push_back(job);
    }

    fn spawn_awaited(&self, _: u32, job: Job) {
        self.awaited.lock().unwrap().push_back(job);
    }

    fn help(&self, _: Jobs) -> bool {
        let job = self.jobs.lock().unwrap().pop_front();
        job.map(|job| job()).is_some()
    }

    fn parallelism(&self) -> usize {
        8
    }
}

/// The built-in engine, with the most changes it got at once.
struct Counted(BfsLightEngine, AtomicUsize);

impl LightEngine for Counted {
    fn initialize_light(&self, targets: &mut [ProtoChunk]) {
        self.0.initialize_light(targets);
    }

    fn light_chunks(&self, targets: &mut [ProtoChunk], neighbours: &mut Neighbours<'_>) {
        self.0.light_chunks(targets, neighbours);
    }

    fn relight(&self, changes: &[BlockPos], area: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        self.1.fetch_max(changes.len(), Ordering::Relaxed);
        self.0.relight(changes, area)
    }

    fn relight_part(
        &self,
        changes: &[BlockPos],
        area: &Neighbours<'_>,
    ) -> Vec<(ChunkPos, ChunkLight)> {
        self.1.fetch_max(changes.len(), Ordering::Relaxed);
        self.0.relight_part(changes, area)
    }

    fn changes_light(&self, old: u16, new: u16) -> bool {
        self.0.changes_light(old, new)
    }
}

struct World {
    chunks: Chunks,
    pool: Arc<Busy>,
    engine: Arc<Counted>,
    tickets: Vec<TicketId>,
}

impl World {
    /// The world in `store`, its edited chunks and those around them loaded.
    fn open(store: Arc<dyn ChunkStore>) -> Self {
        Self::open_in(store, true)
    }

    fn open_in(store: Arc<dyn ChunkStore>, has_sky_light: bool) -> Self {
        common::install();
        let info = WorldInfo {
            has_sky_light,
            biomes: Arc::from(["minecraft:plains".to_owned()]),
            ..common::world_info(&std::env::temp_dir())
        };
        let pool = Arc::new(Busy::default());
        let engine = Arc::new(Counted(BfsLightEngine::new(&info), AtomicUsize::new(0)));
        let slots = ChunkSlots {
            store,
            codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
            generator: Arc::new(FlatGenerator::classic(&info)),
            light: Arc::clone(&engine) as Arc<dyn LightEngine>,
            executor: Arc::clone(&pool) as Arc<dyn Executor>,
        };
        let chunks = Chunks::new(info, ChunkSettings::default(), slots);
        let mut world = World {
            chunks,
            pool,
            engine,
            tickets: Vec::new(),
        };
        world.load();
        world
    }

    fn load(&mut self) {
        for pos in area(2) {
            self.tickets.push(self.chunks.add_ticket(pos, 33));
        }
        for _ in 0..1000 {
            if area(2).all(|pos| self.chunks.is_loaded_full(pos)) {
                break;
            }
            self.run();
        }
    }

    /// A tick and every job queued then.
    fn run(&mut self) {
        self.chunks.tick();
        while self.pool.help(Jobs::Any) {}
        let awaited = std::mem::take(&mut *self.pool.awaited.lock().unwrap());
        for job in awaited {
            job();
        }
    }

    /// Fills the edited sections with leaves and lanterns.
    fn edit(&mut self) {
        let (leaves, lantern) = (
            ids::OAK_LEAVES.default_state().0,
            ids::SEA_LANTERN.default_state().0,
        );
        let mut write = SectionWrite::default();
        for pos in area(0) {
            for section in SECTIONS {
                let new = |index| Some(if index == 77 { lantern } else { leaves });
                let section = SectionPos::new(pos.x, section, pos.z);
                let changed = self.chunks.set_section_blocks(section, new, &mut write);
                assert_eq!(changed, Some(4096));
            }
        }
    }

    /// The light of the edited chunks and their neighbours is that of their blocks.
    fn check_light(&self) {
        self.check(1, false);
    }

    /// [`Self::check_light`] of loaded chunks, the edited ones and those up to `around` next to
    /// them: layers that follow from the others are not stored.
    fn check_loaded_light(&self, around: i32) {
        self.check(around, true);
    }

    fn check(&self, around: i32, loaded: bool) {
        let mut reference: Vec<Arc<ProtoChunk>> = area(2)
            .map(|pos| Arc::clone(self.chunks.chunk(pos).unwrap()))
            .collect();
        for pos in area(0) {
            let mut area = Neighbours::new(&mut reference);
            self.engine.0.relight_area(pos, &mut area);
        }
        let reference = Neighbours::new(&mut reference);
        for pos in area(around) {
            let chunk = self.chunks.chunk(pos).unwrap();
            assert_eq!(chunk.status, ChunkStatus::Full);
            let (ours, theirs) = (chunk.chunk.light(), reference.get(pos).unwrap());
            let theirs = theirs.chunk.light();
            for layer in 0..ours.len() {
                let [sky, expected] = [ours, theirs].map(|light| match &light.sky()[layer] {
                    LightNibbles::Absent if loaded => {
                        LightNibbles::sky_below(&light.sky()[layer + 1..])
                    }
                    kept => kept.clone(),
                });
                assert_eq!(sky, expected, "sky layer {layer} of {pos:?}");
                let (block, expected) = (&ours.block()[layer], &theirs.block()[layer]);
                if loaded {
                    assert!(
                        block.same_levels(expected),
                        "block layer {layer} of {pos:?}"
                    );
                } else {
                    assert_eq!(block, expected, "block layer {layer} of {pos:?}");
                }
            }
        }
    }
}

/// The edited chunks and those up to `around` next to them.
fn area(around: i32) -> impl Iterator<Item = ChunkPos> {
    (-around..Z + around).flat_map(move |z| (-around..X + around).map(move |x| ChunkPos::new(x, z)))
}

#[test]
fn a_large_edit_is_lit_by_several_updates_at_once() {
    let mut world = World::open(Arc::new(MemoryStore::default()));
    world.edit();
    world.chunks.end_tick();
    let at_once = world.pool.awaited.lock().unwrap().len();
    assert!(at_once > 1, "{at_once} light update for the whole edit");
    let mut ticks = 0;
    while world.chunks.relights().computed < u64::from((X * Z).unsigned_abs()) {
        world.run();
        ticks += 1;
        assert!(ticks < 100, "the light does not end");
    }
    world.chunks.tick();
    // Independent updates never throw each other's light away.
    assert_eq!(world.chunks.relights().discarded, 0);
    let most = world.engine.1.load(Ordering::Relaxed);
    assert!(most <= 1 << 18, "an update of {most} blocks");
    world.check_light();
}

#[test]
fn a_blocking_save_does_not_wait_for_the_light_of_a_large_edit() {
    let store = Arc::new(MemoryStore::default());
    let mut world = World::open(Arc::clone(&store) as Arc<dyn ChunkStore>);
    world.edit();
    world.chunks.end_tick();
    let start = Instant::now();
    world.chunks.save_all(true);
    let took = start.elapsed();
    assert!(took < Duration::from_secs(20), "the save took {took:?}");
    assert_eq!(world.chunks.relights().computed, 0, "no light was computed");
    // As after a kill right after the save: only the store is left.
    let again = World::open(store as Arc<dyn ChunkStore>);
    for pos in area(1) {
        let (saved, live) = (again.chunks.chunk(pos), world.chunks.chunk(pos));
        let (saved, live) = (&saved.unwrap().chunk, &live.unwrap().chunk);
        for y in -64..320 {
            for (x, z) in (0..256).map(|i| (i & 15, i >> 4)) {
                assert_eq!(saved.block(x, y, z), live.block(x, y, z));
            }
        }
    }
    again.check_light();
    // The world that goes on lights its chunks and saves them again.
    assert!(world.chunks.save_state().0 >= area(1).count());
    for _ in 0..100 {
        world.run();
    }
    world.check_light();
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % bound as u64).unwrap()
    }
}

/// Changes a few or many blocks of a random section, one by one or together.
fn change(world: &mut World, random: &mut Random) {
    let blocks = [
        ids::AIR,
        ids::STONE,
        ids::GLOWSTONE,
        ids::OAK_LEAVES,
        ids::WATER,
        ids::TORCH,
    ];
    // Two chunks next to each other, the lowest, the highest and a section between them.
    let x = i32::try_from(random.below(2)).unwrap();
    let section = SectionPos::new(x, [-4, 3, 19][random.below(3)], 0);
    let mut picked = BlockMask::EMPTY;
    let count = [1, 40, 63, 64, 65, 700, 4096][random.below(7)];
    let mut left = count;
    while left > 0 {
        let index = random.below(4096);
        // Small changes lie at the border of the two chunks.
        let border = index & !15 | if x == 0 { 15 } else { 0 };
        let index = match count {
            4096 => left - 1,
            700 => index,
            _ => border,
        };
        left -= usize::from(picked.insert(index));
    }
    let (kind, seed) = (random.below(7), random.below(97));
    let state = |index: usize| {
        let block = blocks.get(kind);
        let mixed = &blocks[(index * 7 + index / 256 + seed) % blocks.len()];
        block.unwrap_or(mixed).default_state().0
    };
    if random.below(2) == 0 {
        let new = |index| picked.contains(index).then(|| state(index));
        let changed = world
            .chunks
            .set_section_blocks(section, new, &mut SectionWrite::default());
        assert!(changed.is_some());
    } else {
        for index in picked.iter() {
            let pos = BlockMask::position(section, index);
            world.chunks.set_block(pos, state(index));
        }
    }
}

#[test]
fn few_and_many_changes_of_sections_are_lit_alike() {
    for has_sky_light in [true, false] {
        for seed in 1..=4 {
            let mut random = Random(seed * 0x9E37_79B9);
            let mut world = World::open_in(Arc::new(MemoryStore::default()), has_sky_light);
            for _ in 0..5 {
                for _ in 0..=random.below(4) {
                    change(&mut world, &mut random);
                }
                // The update of these changes runs only after the next ones.
                world.chunks.end_tick();
                change(&mut world, &mut random);
                if random.below(2) == 0 {
                    world.run();
                }
            }
            for _ in 0..10 {
                world.run();
            }
            world.check_light();
        }
    }
}

#[test]
fn chunks_unloaded_right_after_an_edit_keep_its_light() {
    let mut world = World::open(Arc::new(MemoryStore::default()));
    world.edit();
    for ticket in std::mem::take(&mut world.tickets) {
        world.chunks.remove_ticket(ticket);
    }
    for _ in 0..1000 {
        if !area(2).any(|pos| world.chunks.is_loaded_full(pos)) {
            break;
        }
        world.run();
    }
    assert!(!area(2).any(|pos| world.chunks.is_loaded_full(pos)));
    world.load();
    // The chunks around lost light when these unloaded (`forget_unkept_light`).
    world.check_loaded_light(0);
}

#[test]
fn a_save_with_light_has_the_light_of_a_large_edit() {
    let store = Arc::new(MemoryStore::default());
    let mut world = World::open(Arc::clone(&store) as Arc<dyn ChunkStore>);
    world.edit();
    world.chunks.save_with_light();
    let (done, saved) = std::sync::mpsc::channel();
    let then = move |ok| done.send(ok).unwrap();
    world.chunks.when_saved(Box::new(then));
    let mut ticks = 0;
    let ok = loop {
        world.chunks.autosave_step(Duration::from_secs(1));
        if let Ok(ok) = saved.try_recv() {
            break ok;
        }
        world.run();
        ticks += 1;
        assert!(ticks < 100, "the save does not end");
    };
    assert!(ok);
    let edited = u64::from((X * Z).unsigned_abs());
    assert!(world.chunks.relights().computed >= edited);
    let again = World::open(store as Arc<dyn ChunkStore>);
    again.check_loaded_light(1);
    assert_eq!(again.chunks.relights().computed, 0);
}
