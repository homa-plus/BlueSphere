//! Full chunks whose stored light is not trusted (no `isLightOn`) at the border of the loaded
//! area: they are lit again only once a chunk next to them is needed. Until then they are saved
//! with the light they were stored with.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::{ChunkLight, LightNibbles};
use soulshale_chunk::slots::{
    ChunkCodec, ChunkStatus, ChunkStore, DimensionId, FlatGenerator, MemoryStore, Neighbours,
    ProtoChunk, WorldInfo,
};
use soulshale_data::block::ids;
use soulshale_light::BfsLightEngine;
use soulshale_storage::{AnvilCodec, Compression, OwnCodec, blocking};
use soulshale_world::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, Jobs};

type Job = Box<dyn FnOnce() + Send>;

/// Runs the jobs when the test does.
#[derive(Default)]
struct Pool(Mutex<VecDeque<Job>>);

impl Executor for Pool {
    fn spawn(&self, _: u32, job: Job) {
        self.0.lock().unwrap().push_back(job);
    }

    fn help(&self, _: Jobs) -> bool {
        let job = self.0.lock().unwrap().pop_front();
        job.map(|job| job()).is_some()
    }
}

const CENTER: ChunkPos = ChunkPos { x: 0, z: 0 };
const DIMENSION: DimensionId = DimensionId(0);

fn info() -> WorldInfo {
    common::install();
    WorldInfo {
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        ..common::world_info(&std::env::temp_dir())
    }
}

struct World {
    chunks: Chunks,
    pool: Arc<Pool>,
}

impl World {
    fn open(store: &Arc<MemoryStore>, codec: &Arc<dyn ChunkCodec>) -> Self {
        let info = info();
        let pool = Arc::new(Pool::default());
        let slots = ChunkSlots {
            store: Arc::clone(store) as Arc<dyn ChunkStore>,
            codec: Arc::clone(codec),
            generator: Arc::new(FlatGenerator::classic(&info)),
            light: Arc::new(BfsLightEngine::new(&info)),
            executor: Arc::clone(&pool) as Arc<dyn Executor>,
        };
        World {
            chunks: Chunks::new(info, ChunkSettings::default(), slots),
            pool,
        }
    }

    fn run(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.chunks.tick();
            while self.pool.help(Jobs::Any) {}
        }
    }
}

fn area(radius: i32) -> Vec<ChunkPos> {
    let side = move || -radius..=radius;
    side()
        .flat_map(|z| side().map(move |x| ChunkPos::new(x, z)))
        .collect()
}

/// The chunks around the centre: loaded for its light, not lit themselves.
fn ring() -> Vec<ChunkPos> {
    area(1).into_iter().filter(|&pos| pos != CENTER).collect()
}

fn stored(store: &MemoryStore, codec: &dyn ChunkCodec, at: &[ChunkPos]) -> Vec<ProtoChunk> {
    blocking::load(store, codec, DIMENSION, at)
        .into_iter()
        .map(|chunk| chunk.unwrap().unwrap())
        .collect()
}

/// The levels light has where it is stored; the layers without data read alike.
fn levels(light: &ChunkLight) -> Vec<[u8; 2048]> {
    let sky = light.sky().iter().map(|layer| match layer {
        LightNibbles::Absent => LightNibbles::Uniform(15).to_bytes(),
        layer => layer.to_bytes(),
    });
    sky.chain(light.block().iter().map(LightNibbles::to_bytes))
        .collect()
}

fn check_kept(store: &MemoryStore, codec: &dyn ChunkCodec, before: &[ProtoChunk], when: &str) {
    for (now, before) in stored(store, codec, &ring()).iter().zip(before) {
        let pos = now.pos;
        assert_eq!(now.status, ChunkStatus::Full, "{when}: {pos:?}");
        assert!(!now.light_on, "{when}: {pos:?} was not lit");
        assert!(
            levels(now.chunk.light()) == levels(before.chunk.light()),
            "{when}: the stored light of {pos:?} changed"
        );
    }
}

#[test]
fn a_ring_of_unlit_full_chunks_keeps_its_stored_light() {
    let info = info();
    let codecs: [Arc<dyn ChunkCodec>; 2] = [
        Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
        Arc::new(OwnCodec::new(&info, 3)),
    ];
    for codec in codecs {
        let store = Arc::new(MemoryStore::default());
        // A lit world with a lamp in every chunk.
        let mut world = World::open(&store, &codec);
        for pos in area(2) {
            world.chunks.add_ticket(pos, 33);
        }
        world.run(100);
        for pos in area(2) {
            let lamp = BlockPos::new((pos.x << 4) + 8, -50, (pos.z << 4) + 8);
            let state = ids::SEA_LANTERN.default_state().0;
            assert!(world.chunks.set_block(lamp, state).is_some());
        }
        world.run(100);
        world.chunks.save_all(true);
        drop(world);
        // The light of the ring is not trusted any more.
        let mut unlit = stored(&store, &*codec, &ring());
        for chunk in &mut unlit {
            assert!(chunk.light_on);
            chunk.light_on = false;
        }
        let refs: Vec<&ProtoChunk> = unlit.iter().collect();
        for saved in blocking::save(&*store, &*codec, DIMENSION, &refs) {
            saved.unwrap();
        }

        // Saved while the chunk they surround is loaded, and when they unload.
        let mut world = World::open(&store, &codec);
        let ticket = world.chunks.add_ticket(CENTER, 33);
        world.run(100);
        assert!(world.chunks.is_loaded_full(CENTER));
        world.chunks.save_all(true);
        check_kept(&store, &*codec, &unlit, "save");
        world.chunks.remove_ticket(ticket);
        let mut world = World::open(&store, &codec);
        let ticket = world.chunks.add_ticket(CENTER, 33);
        world.run(100);
        world.chunks.remove_ticket(ticket);
        // Their saves are still being encoded when they are needed again: they are lit first.
        for _ in 0..1000 {
            world.chunks.tick();
            if !world.pool.0.lock().unwrap().is_empty() {
                break;
            }
        }
        for pos in area(2) {
            world.chunks.add_ticket(pos, 33);
        }
        world.chunks.tick();
        for pos in ring() {
            assert!(
                world.chunks.chunk(pos).is_none_or(|c| c.light_on),
                "{pos:?} went live unlit"
            );
        }
        while world.pool.help(Jobs::Any) {}
        check_kept(&store, &*codec, &unlit, "unload");
        world.run(200);
        let mut reference: Vec<Arc<ProtoChunk>> = area(2)
            .into_iter()
            .map(|pos| Arc::clone(world.chunks.chunk(pos).unwrap()))
            .collect();
        BfsLightEngine::new(&info).relight_area(CENTER, &mut Neighbours::new(&mut reference));
        for chunk in reference.iter().filter(|c| ring().contains(&c.pos)) {
            let lit = world.chunks.chunk(chunk.pos).unwrap();
            assert!(lit.light_on);
            assert!(
                levels(lit.chunk.light()) == levels(chunk.chunk.light()),
                "the light of {:?} is not that of its blocks",
                chunk.pos
            );
        }
    }
}
