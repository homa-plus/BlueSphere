//! The caches the threads of a generator share: a worker at the idle priority can lose its core
//! while it holds one, and a world thread that generates a chunk must not wait for it.

use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;
use soulshale_base::ChunkPos;

use super::{DimensionSpec, NeighbourBiomes, TerrainGenerator, TerrainJob};
use crate::ReferencedStarts;
use crate::test_support::packs;

fn generator() -> TerrainGenerator {
    let source = json!({"type": "minecraft:multi_noise", "preset": "minecraft:overworld"});
    let spec = DimensionSpec {
        noise_settings: "minecraft:overworld",
        biome_source: &source,
        min_y: -64,
        height: 384,
        has_sky_light: true,
    };
    TerrainGenerator::new(packs(), spec, 42).expect("generator")
}

/// The block states of a chunk after the terrain step.
fn terrain(generator: &TerrainGenerator) -> Vec<u16> {
    let mut area: Vec<_> = (0..9)
        .map(|i| generator.new_chunk(ChunkPos::new(i % 3 - 1, i / 3 - 1)))
        .collect();
    generator.generate_biomes(&mut area);
    let neighbours = NeighbourBiomes::collect(|dx, dz| {
        &area[usize::try_from((dz + 1) * 3 + dx + 1).expect("in the area")]
    });
    let mut jobs = [TerrainJob {
        chunk: area.swap_remove(4),
        neighbours,
        structures: ReferencedStarts::empty(),
        blender: None,
    }];
    generator.generate_terrain(&mut jobs);
    let chunk = &jobs[0].chunk;
    (chunk.min_y()..=chunk.max_y())
        .flat_map(|y| (0..256).map(move |i| (i & 15, y, i >> 4)))
        .map(|(x, y, z)| chunk.block(x, y, z).0)
        .collect()
}

#[test]
fn a_chunk_never_waits_for_a_locked_cache() {
    let expected = terrain(&generator());
    let generator = generator();
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let climates: Vec<_> = (generator.carver_climates.shards.iter())
            .map(|shard| shard.lock().unwrap())
            .collect();
        let levels = generator.surface_levels.levels.lock().unwrap();
        let statuses = generator.surface_levels.statuses.lock().unwrap();
        let corners = generator.corners.lock();
        let plans = generator.carver_plans.lock();
        let generator = &generator;
        scope.spawn(move || tx.send(terrain(generator)));
        let made = rx.recv_timeout(Duration::from_secs(60));
        drop((climates, levels, statuses, corners, plans));
        assert!(made.is_ok(), "the chunk waited for a locked cache");
        assert!(made.is_ok_and(|made| made == expected), "another chunk");
    });
}
