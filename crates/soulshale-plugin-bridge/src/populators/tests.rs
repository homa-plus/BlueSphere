//! Which parts generate a chunk, and in which order: every part, built-in, a plugin generator's
//! or a populator, puts its own block on top of one column.

use std::sync::{Arc, LazyLock};

use soulshale_abi::slots::{GenStepMask, gen_stage, gen_step};
use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    BuiltInChanges, ChunkGenerator, ChunkGeneratorProvider, ChunkStatus, FeatureSteps, Neighbours,
    ProtoChunk, TerrainHook, TerrainStep, TerrainSteps, WorldInfo,
};
use soulshale_plugin::Concurrent;
use soulshale_plugin::prelude::{ConcurrentPlugin, Load, Result};
use soulshale_plugin::slots::{self, GenChunkView};
use soulshale_plugin_host::PluginHost;

use super::with_populators;
use crate::chunk_generator::{create_named, take_chunk_generator};

const NOISE: u16 = 1;
const SURFACE: u16 = 2;
const CARVERS: u16 = 3;
const FEATURES: u16 = 4;
const STRUCTURES: u16 = 5;
/// The populators of the two stages.
const AFTER_SURFACE: u16 = 6;
const AFTER_FEATURES: u16 = 7;

/// The block of a plugin generator's own part.
const fn own(step: u32) -> u16 {
    10 + step.trailing_zeros() as u16
}

/// The named generators: (name, built-in steps, own steps, the column with populators).
const GENERATORS: [(&str, u32, u32, &[u16]); 4] = [
    (
        "noise",
        gen_step::NOISE,
        gen_step::CAVES,
        &[NOISE, own(gen_step::CAVES), AFTER_SURFACE, AFTER_FEATURES],
    ),
    (
        "decorated",
        gen_step::NOISE | gen_step::DECORATIONS,
        gen_step::POPULATE,
        &[
            NOISE,
            AFTER_SURFACE,
            FEATURES,
            own(gen_step::POPULATE),
            AFTER_FEATURES,
        ],
    ),
    (
        "own",
        0,
        gen_step::NOISE | gen_step::POPULATE,
        &[
            own(gen_step::NOISE),
            AFTER_SURFACE,
            own(gen_step::POPULATE),
            AFTER_FEATURES,
        ],
    ),
    ("nothing", 0, 0, &[AFTER_SURFACE, AFTER_FEATURES]),
];

struct Generator(GenStepMask);

impl slots::ChunkGenerator for Generator {
    fn steps(&self) -> GenStepMask {
        self.0
    }

    fn step(&self, step: u32, chunks: &mut [GenChunkView<'_>]) -> Result<()> {
        for chunk in chunks {
            put_in_view(chunk, own(step));
        }
        Ok(())
    }
}

/// Puts `block` on the first column of the view's centre chunk.
fn put_in_view(chunk: &mut GenChunkView<'_>, block: u16) {
    let w = chunk.width();
    let corner = 16 * chunk.radius() as usize;
    let free = chunk
        .blocks()
        .iter_mut()
        .skip(corner * w + corner)
        .step_by(w * w)
        .find(|b| **b == 0);
    *free.expect("room in the column") = u32::from(block);
}

fn put(chunk: &mut ProtoChunk, block: u16) {
    let y = (0..32).find(|&y| chunk.chunk.block(0, y, 0) == Some(0));
    chunk.chunk.set_block(0, y.expect("room"), 0, block);
}

struct Parts;

impl ConcurrentPlugin for Parts {
    fn load(_load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let generator = |built_in, plugin| {
            Generator(GenStepMask {
                size: soulshale_plugin::record_size::<GenStepMask>(),
                built_in,
                plugin,
            })
        };
        for (name, built_in, plugin, _) in GENERATORS {
            slots::Generator::named(name)
                .register(move |_| Ok(Box::new(generator(built_in, plugin))))?;
        }
        slots::Generator::named("replacer")
            .replace()
            .register(move |_| Ok(Box::new(generator(0, gen_step::BEDROCK))))?;
        for (stage, block) in [
            (gen_stage::AFTER_FEATURES, AFTER_FEATURES),
            (gen_stage::AFTER_SURFACE, AFTER_SURFACE),
        ] {
            slots::populator(stage, move |_, chunks| {
                for chunk in chunks {
                    put_in_view(chunk, block);
                }
                Ok(())
            })?;
        }
        Ok(Parts)
    }
}

const MANIFEST: &str = r#"
id = "parts"
name = "parts"
version = "1.0.0"
api = "1.0"
library = "parts"
threading = "concurrent"
provides = ["chunk-generator"]
"#;

extern "C" fn entry() -> *const soulshale_abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Parts>>()
}

/// The server's built-in generator.
struct BuiltIn(WorldInfo);

impl ChunkGenerator for BuiltIn {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(
        &self,
        status: ChunkStatus,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
    ) {
        match status {
            ChunkStatus::Terrain => {
                self.generate_terrain_steps(targets, neighbours, TerrainSteps::ALL, &mut |_, _| {});
            }
            ChunkStatus::Features => {
                self.generate_features_steps(targets, neighbours, FeatureSteps::ALL);
            }
            _ => {}
        }
    }

    fn generate_terrain_steps(
        &self,
        targets: &mut [ProtoChunk],
        _: &mut Neighbours<'_>,
        steps: TerrainSteps,
        hook: TerrainHook<'_>,
    ) {
        for target in targets {
            for (step, runs, block) in [
                (TerrainStep::Noise, steps.noise, NOISE),
                (TerrainStep::Surface, steps.surface, SURFACE),
                (TerrainStep::Carvers, steps.carvers, CARVERS),
            ] {
                if runs {
                    put(target, block);
                }
                hook(step, target);
            }
        }
    }

    fn generate_features_steps(
        &self,
        targets: &mut [ProtoChunk],
        _: &mut Neighbours<'_>,
        steps: FeatureSteps,
    ) {
        for target in targets {
            if steps.features {
                put(target, FEATURES);
            }
            if steps.structures {
                put(target, STRUCTURES);
            }
        }
    }

    fn generates_groups(&self) -> bool {
        true
    }
}

struct BuiltInProvider;

impl ChunkGeneratorProvider for BuiltInProvider {
    fn create(&self, world: &WorldInfo) -> std::result::Result<Arc<dyn ChunkGenerator>, String> {
        Ok(Arc::new(BuiltIn(world.clone())))
    }

    fn create_with(
        &self,
        world: &WorldInfo,
        _: &BuiltInChanges,
    ) -> std::result::Result<Arc<dyn ChunkGenerator>, String> {
        self.create(world)
    }
}

fn world() -> WorldInfo {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    WorldInfo {
        dimension: "test:world".to_owned(),
        dir: soulshale_platform::env::temp_dir(),
        min_y: 0,
        height: 32,
        seed: 1,
        has_sky_light: true,
        biomes: vec!["minecraft:plains".to_owned()].into(),
        default_biome: 0,
        air: 0,
    }
}

/// The plugin is linked into the test, so it loads once.
static HOST: LazyLock<PluginHost> = LazyLock::new(|| {
    let host = PluginHost::empty();
    let loaded = host.load_linked(MANIFEST, entry);
    // The SDK's panic hook writes to the plugin log: the reason goes to the test's output.
    println!("{loaded:?}");
    loaded.expect("the plugin loads");
    host
});

/// Checks the column of a chunk `generator` generates.
fn check(what: &str, generator: &Arc<dyn ChunkGenerator>, expected: &[u16]) {
    let column = column(generator);
    println!("{what}: {column:?}, expected {expected:?}");
    assert_eq!(column, expected, "{what}");
}

fn column(generator: &Arc<dyn ChunkGenerator>) -> Vec<u16> {
    let mut target = [generator.new_chunk(ChunkPos::new(0, 0))];
    for status in [ChunkStatus::Terrain, ChunkStatus::Features] {
        generator.generate(status, &mut target, &mut Neighbours::new(&mut []));
        target[0].status = status;
    }
    (0..)
        .map_while(|y| target[0].chunk.block(0, y, 0))
        .take_while(|&block| block != 0)
        .collect()
}

#[test]
fn populators_run_after_the_parts_a_named_generator_chose() {
    let (host, world) = (&*HOST, world());
    for (name, _, _, expected) in GENERATORS {
        let named = host.named_generator(name).expect("registered");
        let generator =
            create_named(&named, &world, ("world", 1), "", &BuiltInProvider).expect("a generator");
        let without: Vec<u16> = expected
            .iter()
            .copied()
            .filter(|b| ![AFTER_SURFACE, AFTER_FEATURES].contains(b))
            .collect();
        check(&format!("{name} without populators"), &generator, &without);
        let populating = with_populators(generator, &world, host.chunk_populators());
        check(name, &populating, expected);
    }
    assert_eq!(host.generator_failures().len(), 0);
}

#[test]
fn populators_run_after_the_built_in_steps() {
    let (host, world) = (&*HOST, world());
    let with = |stages: &[u32]| {
        let mut populators = host.chunk_populators();
        populators.retain(|p| stages.contains(&p.stage()));
        let generator = BuiltInProvider.create(&world).expect("a generator");
        with_populators(generator, &world, populators)
    };
    let both = with(&[gen_stage::AFTER_SURFACE, gen_stage::AFTER_FEATURES]);
    let all = [
        NOISE,
        SURFACE,
        CARVERS,
        AFTER_SURFACE,
        FEATURES,
        STRUCTURES,
        AFTER_FEATURES,
    ];
    check("built-in", &both, &all);
    // A populated chunk must not depend on the group its features ran in.
    assert!(!both.generates_groups());
    assert!(with(&[gen_stage::AFTER_SURFACE]).generates_groups());
}

#[test]
fn a_plugin_in_the_generator_slot_leaves_named_generators_the_built_in_parts() {
    let (host, world) = (&*HOST, world());
    let (_, slot) =
        take_chunk_generator(host, || Box::new(BuiltInProvider)).expect("a filled slot");
    let replaced = slot.create(&world).expect("a generator");
    check("replaced", &replaced, &[own(gen_step::BEDROCK)]);
    let named = host.named_generator("noise").expect("registered");
    let generator = create_named(&named, &world, ("world", 1), "", &slot).expect("a generator");
    check("noise", &generator, &[NOISE, own(gen_step::CAVES)]);
}
