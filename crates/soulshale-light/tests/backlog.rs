//! The light of an edit of hundreds of thousands of blocks: it is computed in several updates
//! that run at once, and a save that blocks its caller does not wait for all of it. In the end
//! the light is that of the blocks.

mod common;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use soulshale_base::{BlockPos, ChunkPos, SectionPos};
use soulshale_chunk::SectionWrite;
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkStatus, ChunkStore, FlatGenerator, LightEngine, MemoryStore, Neighbours, ProtoChunk,
    WorldInfo,
};
use soulshale_data::block::ids;
use soulshale_light::BfsLightEngine;
use soulshale_storage::{AnvilCodec, Compression};
use soulshale_world::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, Jobs};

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
}

impl World {
    /// The world in `store`, its edited chunks and those around them loaded.
    fn open(store: Arc<dyn ChunkStore>) -> Self {
        common::install();
        let info = WorldInfo {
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
        let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
        for pos in area(2) {
            chunks.add_ticket(pos, 33);
        }
        let mut world = World {
            chunks,
            pool,
            engine,
        };
        for _ in 0..1000 {
            if area(2).all(|pos| world.chunks.is_loaded_full(pos)) {
                break;
            }
            world.run();
        }
        world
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
        let mut reference: Vec<Arc<ProtoChunk>> = area(2)
            .map(|pos| Arc::clone(self.chunks.chunk(pos).unwrap()))
            .collect();
        for pos in area(0) {
            let mut area = Neighbours::new(&mut reference);
            self.engine.0.relight_area(pos, &mut area);
        }
        let reference = Neighbours::new(&mut reference);
        for pos in area(1) {
            let chunk = self.chunks.chunk(pos).unwrap();
            assert_eq!(chunk.status, ChunkStatus::Full);
            let (ours, theirs) = (chunk.chunk.light(), reference.get(pos).unwrap());
            let theirs = theirs.chunk.light();
            for layer in 0..ours.len() {
                let (sky, block) = (&ours.sky()[layer], &ours.block()[layer]);
                assert_eq!(sky, &theirs.sky()[layer], "sky layer {layer} of {pos:?}");
                assert_eq!(
                    block,
                    &theirs.block()[layer],
                    "block layer {layer} of {pos:?}"
                );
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
