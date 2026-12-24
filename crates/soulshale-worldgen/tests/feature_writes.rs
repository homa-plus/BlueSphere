//! Every block a feature changes is reported: to the record `/place` replays on the world
//! ([`WorldGenRegion::record_writes`]) and to the live world of plugins and growing plants
//! ([`WorldGenRegion::set_live`]). A feature that writes past both reports success and leaves
//! the world as it was.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "test data: indices inside a chunk fit the target types"
)]

mod common;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use soulshale_base::random::{DecorationRandom, LegacyRandom};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::HeightmapKind;
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_data::registry::Registry;
use soulshale_nbt::Tag;
use soulshale_worldgen::feature::region::LiveLevel;
use soulshale_worldgen::place::CommandFeature;
use soulshale_worldgen::{
    DimensionSpec, NeighbourBiomes, ProtoChunk, ReferencedStarts, TerrainGenerator, TerrainJob,
};

/// 3×3 chunks to place in.
struct Site {
    generator: Arc<TerrainGenerator>,
    chunks: Vec<ProtoChunk>,
}

fn generator(dimension: &str, preset: &Value, min_y: i32, height: i32) -> Arc<TerrainGenerator> {
    let spec = DimensionSpec {
        noise_settings: dimension,
        biome_source: preset,
        min_y,
        height,
        has_sky_light: dimension == "minecraft:overworld",
    };
    Arc::new(TerrainGenerator::new(common::packs(), spec, 4711).expect("generator"))
}

/// The terrain around chunk (0, 0), as the command copies it: packed sections.
fn site(generator: &Arc<TerrainGenerator>) -> Site {
    let mut biomes: Vec<ProtoChunk> = (0..25)
        .map(|i| generator.new_chunk(ChunkPos::new(i % 5 - 2, i / 5 - 2)))
        .collect();
    generator.generate_biomes(&mut biomes);
    let mut jobs = Vec::new();
    for z in 1..4 {
        for x in 1..4 {
            let at = |dx: i32, dz: i32| &biomes[((z + dz) * 5 + x + dx) as usize];
            jobs.push(TerrainJob {
                chunk: at(0, 0).clone(),
                neighbours: NeighbourBiomes::collect(at),
                structures: ReferencedStarts::empty(),
                blender: None,
            });
        }
    }
    generator.generate_terrain(&mut jobs);
    let chunks = jobs
        .into_iter()
        .map(|mut job| {
            job.chunk.pack_blocks();
            live_copy(
                job.chunk.pos(),
                job.chunk.min_y(),
                job.chunk.take_sections(),
            )
        })
        .collect();
    Site {
        generator: Arc::clone(generator),
        chunks,
    }
}

fn live_copy(
    pos: ChunkPos,
    min_y: i32,
    sections: Vec<Arc<soulshale_chunk::Section>>,
) -> ProtoChunk {
    ProtoChunk::from_sections(pos, min_y, sections, true)
}

/// Layers of blocks from the bottom: `(top y, state)`, air above; all of one biome.
fn layers(generator: &Arc<TerrainGenerator>, biome: &str, layers: &[(i32, BlockState)]) -> Site {
    let biome = generator.biomes().id_of(biome).expect("biome");
    let chunks = (0..9)
        .map(|i| {
            let pos = ChunkPos::new(i % 3 - 1, i / 3 - 1);
            let empty = generator.new_chunk(pos);
            let mut chunk = ProtoChunk::new(pos, empty.min_y(), empty.height(), biome);
            let mut y = chunk.min_y();
            for &(top, state) in layers {
                for y in y..=top {
                    for i in 0..256 {
                        let (x, z) = (pos.min_block_x() + i % 16, pos.min_block_z() + i / 16);
                        chunk.set_block_raw(x, y, z, state);
                    }
                }
                y = top + 1;
            }
            chunk.pack_blocks();
            live_copy(pos, chunk.min_y(), chunk.take_sections())
        })
        .collect();
    Site {
        generator: Arc::clone(generator),
        chunks,
    }
}

/// A tunnel along X through the area, two blocks high, as a monster room needs.
fn with_tunnel(mut site: Site) -> Site {
    for chunk in &mut site.chunks[3..6] {
        for x in 0..16 {
            for y in 20..22 {
                chunk.set_block(chunk.pos().min_block_x() + x, y, 8, BlockState::AIR);
            }
        }
    }
    site
}

/// Where a feature is tried: some columns of the middle chunk, at the surfaces and at every
/// floor and ceiling.
fn origins(site: &Site) -> Vec<BlockPos> {
    let chunk = &site.chunks[4];
    let mut out = Vec::new();
    for (x, z) in [(8, 8), (3, 12), (13, 2), (0, 5)] {
        for kind in [HeightmapKind::WorldSurface, HeightmapKind::OceanFloor] {
            out.push(BlockPos::new(
                x,
                chunk.heightmap(kind, x as usize, z as usize) + 1,
                z,
            ));
        }
        for y in chunk.min_y() + 1..chunk.max_y() {
            let solid = |y| !chunk.block(x, y, z).is_air();
            if solid(y) != solid(y - 1) {
                out.push(BlockPos::new(x, y, z));
                out.push(BlockPos::new(x, y - 1, z));
            }
        }
        out.push(BlockPos::new(x, 20, z));
        out.push(BlockPos::new(x, 62, z));
    }
    out
}

/// A live world that keeps what it is given.
struct World {
    before: Vec<ProtoChunk>,
    blocks: Rc<RefCell<HashMap<BlockPos, BlockState>>>,
    new: Vec<(BlockPos, BlockState)>,
}

impl LiveLevel for World {
    fn set_block(&mut self, pos: BlockPos, state: BlockState, _flags: i32) -> bool {
        let Some(chunk) = self.before.iter().find(|c| c.pos() == pos.chunk()) else {
            return false;
        };
        if chunk.is_outside(pos.y) {
            return false;
        }
        let old = self.blocks.borrow_mut().insert(pos, state);
        if old.unwrap_or_else(|| chunk.block(pos.x, pos.y, pos.z)) == state {
            return false;
        }
        self.new.push((pos, state));
        true
    }

    fn schedule_block_tick(&mut self, _pos: BlockPos, _block: BlockId, _delay: i32) {}

    fn schedule_fluid_tick(&mut self, _pos: BlockPos, _fluid: u16, _delay: i32) {}

    fn block(&self, pos: BlockPos) -> BlockState {
        let chunk = self.before.iter().find(|c| c.pos() == pos.chunk());
        let before = || chunk.map_or(BlockState::AIR, |c| c.block(pos.x, pos.y, pos.z));
        self.blocks
            .borrow()
            .get(&pos)
            .copied()
            .unwrap_or_else(before)
    }

    fn store_bees(&mut self, _pos: BlockPos, _bees: &[Tag]) {}

    fn take_changes(&mut self, out: &mut Vec<(BlockPos, BlockState)>) {
        out.append(&mut self.new);
    }
}

/// The blocks that differ between two states of the area (sections still shared are equal).
fn changed(before: &[ProtoChunk], after: &[ProtoChunk]) -> BTreeMap<(i32, i32, i32), BlockState> {
    let mut out = BTreeMap::new();
    for (old, new) in before.iter().zip(after) {
        let pos = old.pos();
        for (i, (a, b)) in old.sections().iter().zip(new.sections()).enumerate() {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            for at in 0..4096_u32 {
                let (x, y, z) = (at & 15, at >> 8, at >> 4 & 15);
                let state = b.block(x, y, z);
                if a.block(x, y, z) != state {
                    let block = (
                        pos.min_block_x() + x as i32,
                        old.min_y() + (i as i32) * 16 + y as i32,
                        pos.min_block_z() + z as i32,
                    );
                    out.insert(block, BlockState(state));
                }
            }
        }
    }
    out
}

/// Places the feature on a copy of the site, recorded or live; how many blocks changed. Fails
/// if the reports do not explain exactly the changes.
fn place(name: &str, site: &Site, feature: &CommandFeature, origin: BlockPos, live: bool) -> usize {
    let mut chunks = site.chunks.clone();
    let reported = Rc::new(RefCell::new(HashMap::new()));
    {
        let mut region = site.generator.region(chunks.iter_mut().collect(), 1);
        if live {
            region.set_live(Box::new(World {
                before: site.chunks.clone(),
                blocks: Rc::clone(&reported),
                new: Vec::new(),
            }));
        } else {
            region.record_writes();
        }
        let mut random = DecorationRandom::legacy(LegacyRandom::new(
            i64::from(origin.x * 31 + origin.y) * 31 + i64::from(origin.z),
        ));
        feature.place(&mut region, &mut random, origin);
        let writes = region.take_writes().into_iter();
        reported
            .borrow_mut()
            .extend(writes.map(|w| (w.pos, w.state)));
    }
    let changed = changed(&site.chunks, &chunks);
    let reported: BTreeMap<_, _> = reported
        .borrow()
        .iter()
        .filter(|(pos, state)| {
            site.chunks
                .iter()
                .find(|c| c.pos() == pos.chunk() && !c.is_outside(pos.y))
                .is_some_and(|c| c.block(pos.x, pos.y, pos.z) != **state)
        })
        .map(|(pos, state)| ((pos.x, pos.y, pos.z), *state))
        .collect();
    assert!(
        changed == reported,
        "{name} at {origin:?} (live: {live}): {} blocks changed, {} reported",
        changed.len(),
        reported.len()
    );
    changed.len()
}

/// Every feature definition in `json`, by type.
fn collect(json: &Value, types: &BTreeSet<String>, out: &mut BTreeMap<String, Vec<Value>>) {
    match json {
        Value::Object(map) => {
            if let Some(kind) = map.get("type").and_then(Value::as_str)
                && types.contains(kind)
            {
                out.entry(kind.to_owned()).or_default().push(json.clone());
            }
            map.values().for_each(|v| collect(v, types, out));
        }
        Value::Array(list) => list.iter().for_each(|v| collect(v, types, out)),
        _ => {}
    }
}

/// Places every definition of a type at each site until it changes blocks, recorded and live;
/// whether one did.
fn places(kind: &str, jsons: &[Value], sites: &[Site], origins: &[Vec<BlockPos>]) -> bool {
    let mut placed = false;
    for json in jsons {
        for (site, origins) in sites.iter().zip(origins) {
            let feature = CommandFeature::load(&site.generator, common::packs(), json)
                .unwrap_or_else(|e| panic!("{kind}: {e}"));
            for &origin in origins {
                if place(kind, site, &feature, origin, false) > 0 {
                    placed |= place(kind, site, &feature, origin, true) > 0;
                    break;
                }
            }
        }
    }
    placed
}

#[test]
fn every_feature_reports_its_block_changes() {
    let packs = common::packs();
    let registry = Registry::by_name("minecraft:worldgen/feature_type").expect("feature types");
    let types: BTreeSet<String> = (0..registry.len())
        .filter_map(|id| registry.name(id as u16).map(str::to_owned))
        .collect();
    let mut features = BTreeMap::new();
    for registry in [
        "minecraft:worldgen/feature",
        "minecraft:worldgen/placed_feature",
    ] {
        for entry in packs.registry(registry).expect("features").entries() {
            let json = serde_json::from_str(entry.json.get()).expect("feature JSON");
            collect(&json, &types, &mut features);
        }
    }
    // Not in the Vanilla pack.
    for json in [
        json!({"type": "minecraft:fill_layer", "height": 0, "state": "minecraft:stone"}),
        json!({"type": "minecraft:replace_single_block", "targets": [{
            "target": {"predicate_type": "minecraft:always_true"}, "state": "minecraft:sponge"
        }]}),
        json!({"type": "minecraft:end_spike", "spikes": [
            {"centerX": 8, "centerZ": 8, "radius": 3, "height": 80, "guarded": true}
        ]}),
    ] {
        collect(&json, &types, &mut features);
    }

    let preset = |name: &str| json!({"type": "minecraft:multi_noise", "preset": name});
    let overworld = generator(
        "minecraft:overworld",
        &preset("minecraft:overworld"),
        -64,
        384,
    );
    let nether = generator("minecraft:nether", &preset("minecraft:nether"), 0, 256);
    let end = generator(
        "minecraft:end",
        &json!({"type": "minecraft:the_end"}),
        0,
        256,
    );
    let stone = ids::STONE.default_state();
    let water = ids::WATER.default_state();
    let block = |name: &str| BlockId::by_name(name).expect("block").default_state();
    let (plains, wastes) = ("minecraft:plains", "minecraft:nether_wastes");
    let sites = [
        site(&overworld),
        site(&nether),
        site(&end),
        layers(&overworld, plains, &[(40, stone), (62, water)]),
        layers(
            &overworld,
            plains,
            &[
                (40, stone),
                (62, water),
                (64, block("minecraft:packed_ice")),
            ],
        ),
        layers(
            &overworld,
            plains,
            &[(60, stone), (64, block("minecraft:grass_block"))],
        ),
        layers(
            &overworld,
            plains,
            &[(10, stone), (15, BlockState::AIR), (60, stone)],
        ),
        layers(
            &overworld,
            "minecraft:snowy_plains",
            &[(64, block("minecraft:snow_block"))],
        ),
        layers(&nether, wastes, &[(40, block("minecraft:crimson_nylium"))]),
        with_tunnel(layers(&overworld, plains, &[(60, stone)])),
    ];
    let origins: Vec<_> = sites.iter().map(origins).collect();

    // The types are independent of each other: they share the cores.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let types: Vec<&String> = types.iter().collect();
    let run = || {
        let mut unplaced = Vec::new();
        while let Some(&kind) = types.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let jsons = features.get(kind).map_or(&[][..], Vec::as_slice);
            if !places(kind, jsons, &sites, &origins) {
                unplaced.push(kind.as_str());
            }
        }
        unplaced
    };
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    let mut unplaced: Vec<&str> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("feature check"))
            .collect()
    });
    unplaced.sort_unstable();
    // A type that places nothing here is not checked.
    assert_eq!(unplaced, ["minecraft:no_op"]);
}
