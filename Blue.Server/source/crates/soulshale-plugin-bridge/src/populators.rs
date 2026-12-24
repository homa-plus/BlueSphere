//! Plugin chunk populators in the world generation: the finished generator of a world, whichever
//! it is, is wrapped so that after its terrain step (noise, surface and carvers) the populators
//! of [`gen_stage::AFTER_SURFACE`] and after its features step those of
//! [`gen_stage::AFTER_FEATURES`] change the generated chunks' blocks, in registration order. They
//! run after the own parts of a plugin's generator too, and whether or not it runs built-in ones
//! (as Bukkit's `World.getPopulators`). Without populators nothing is wrapped. They run on the
//! generation threads.

use std::sync::Arc;

use soulshale_abi::slots::gen_stage;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, CustomBiomes, FeatureSteps, Neighbours, ProtoChunk, StructureHook,
    TerrainHook, TerrainSteps, WorldInfo,
};
use soulshale_data::block::BlockState;
use soulshale_plugin_host::PluginPopulator;

#[cfg(test)]
mod tests;

/// Chunks per call of a populator: each brings a dense array of its blocks.
const BATCH: usize = 4;

/// `generator` of `world`, running `populators` after its stages; `generator` itself when there
/// are none. Not for the built-in generator below a plugin's: the plugin's own parts would run
/// after the populators.
pub fn with_populators(
    generator: Arc<dyn ChunkGenerator>,
    world: &WorldInfo,
    populators: Vec<PluginPopulator>,
) -> Arc<dyn ChunkGenerator> {
    if populators.is_empty() {
        return generator;
    }
    Arc::new(Populating {
        inner: generator,
        populators,
        world: world.clone(),
    })
}

/// A world's generator with the populators after its steps.
struct Populating {
    inner: Arc<dyn ChunkGenerator>,
    populators: Vec<PluginPopulator>,
    world: WorldInfo,
}

#[deny(
    clippy::missing_trait_methods,
    reason = "a wrapper: a default here would hide the inner generator's answer"
)]
impl ChunkGenerator for Populating {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.inner.new_chunk(pos)
    }

    fn generate(
        &self,
        status: ChunkStatus,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
    ) {
        self.inner.generate(status, targets, neighbours);
        let stage = match status {
            ChunkStatus::Terrain => gen_stage::AFTER_SURFACE,
            ChunkStatus::Features => gen_stage::AFTER_FEATURES,
            _ => return,
        };
        // The step of a failed generator is dropped.
        if self.runs_at(stage) && !self.inner.failed() {
            for batch in targets.chunks_mut(BATCH) {
                self.populate(stage, batch);
            }
        }
    }

    fn prepare(&self) {
        self.inner.prepare();
    }

    fn stop(&self) {
        self.inner.stop();
    }

    fn release_memory(&self) {
        self.inner.release_memory();
    }

    fn trim_idle(&self) {
        self.inner.trim_idle();
    }

    fn tables_in_memory(&self) -> bool {
        self.inner.tables_in_memory()
    }

    fn jobs_in_flight(&self) -> (usize, usize) {
        self.inner.jobs_in_flight()
    }

    fn spawns_original_mobs(&self) -> bool {
        self.inner.spawns_original_mobs()
    }

    fn spawn_origin(&self) -> Option<BlockPos> {
        self.inner.spawn_origin()
    }

    /// Not with populators after the features: a group's features run before any of its chunks
    /// is populated, so the blocks would depend on which chunks were grouped. The terrain step
    /// writes only its own chunk.
    fn generates_groups(&self) -> bool {
        self.inner.generates_groups() && !self.runs_at(gen_stage::AFTER_FEATURES)
    }

    /// The inner generator's: populators are filled in for every world (Vanilla's too), whose
    /// work keeps the workers' priority.
    fn runs_plugin_code(&self) -> bool {
        self.inner.runs_plugin_code()
    }

    fn plugins_write_blocks(&self) -> bool {
        true
    }

    fn failed(&self) -> bool {
        self.inner.failed()
    }

    /// The parts alone: populators run after the whole step ([`Self::generate`]).
    fn generate_terrain_steps(
        &self,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
        steps: TerrainSteps,
        hook: TerrainHook<'_>,
    ) {
        self.inner
            .generate_terrain_steps(targets, neighbours, steps, hook);
    }

    fn set_structure_hook(&self, hook: Arc<dyn StructureHook>) {
        self.inner.set_structure_hook(hook);
    }

    fn structure_pieces(
        &self,
        center: ChunkPos,
        radius: u32,
        targets: &[ProtoChunk],
        neighbours: &Neighbours<'_>,
        out: &mut Vec<(BlockPos, BlockPos)>,
    ) {
        self.inner
            .structure_pieces(center, radius, targets, neighbours, out);
    }

    fn set_custom_biomes(&self, biomes: Arc<dyn CustomBiomes>) {
        self.inner.set_custom_biomes(biomes);
    }

    /// The parts alone, as [`Self::generate_terrain_steps`].
    fn generate_features_steps(
        &self,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
        steps: FeatureSteps,
    ) {
        self.inner
            .generate_features_steps(targets, neighbours, steps);
    }
}

impl Populating {
    /// Whether a populator runs at `stage`.
    fn runs_at(&self, stage: u32) -> bool {
        self.populators.iter().any(|p| p.stage() == stage)
    }

    /// Copies the chunks' block state ids out (`((y - min_y) * 16 + z) * 16 + x`), runs the
    /// populators of `stage` on them in order and writes the changed ids back; invalid ids are
    /// ignored.
    fn populate(&self, stage: u32, targets: &mut [ProtoChunk]) {
        let height = usize::try_from(self.world.height).unwrap_or(0);
        let min_y = self.world.min_y;
        let mut chunks: Vec<([i32; 2], Vec<u32>)> = targets
            .iter()
            .map(|t| {
                let mut blocks = Vec::with_capacity(256 * height);
                for y in (min_y..).take(height) {
                    for z in 0..16 {
                        for x in 0..16 {
                            let state = t.chunk.block(x, y, z).unwrap_or(self.world.air);
                            blocks.push(u32::from(state));
                        }
                    }
                }
                ([t.pos.x, t.pos.z], blocks)
            })
            .collect();
        let world = super::chunk_generator::generator_world(&self.world, ("", 0), "");
        for populator in self.populators.iter().filter(|p| p.stage() == stage) {
            populator.populate(&world, &mut chunks);
        }
        // `Chunk::set_block` leaves unchanged blocks alone.
        for (target, (_, after)) in targets.iter_mut().zip(&chunks) {
            let mut changed = false;
            for (y, layer) in (min_y..).zip(after.chunks(256)) {
                for (z, row) in (0u32..).zip(layer.chunks(16)) {
                    for (x, &state) in (0u32..).zip(row) {
                        if let Ok(id) = u16::try_from(state)
                            && BlockState(id).is_valid()
                        {
                            changed |= target.chunk.set_block(x, y, z, id).is_some();
                        }
                    }
                }
            }
            if changed {
                target.note_plugin_blocks();
            }
        }
    }
}
