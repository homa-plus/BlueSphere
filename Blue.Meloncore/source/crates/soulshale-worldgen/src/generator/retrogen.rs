//! Building below the terrain of a chunk whose version had an overworld that ended at Y 0
//! ([`Retrogen`]).

use std::sync::Arc;

use soulshale_chunk::BiomeId;
use soulshale_chunk::slots::Retrogen;
use soulshale_data::names;
use soulshale_datapack::LoadedPacks;

use super::{TerrainGenerator, TerrainJob};
use crate::biome::BiomeRegistry;
use crate::density::CornerCache;
use crate::proto::ProtoChunk;

/// The biomes of `BiomeTags.GENERATED_IN_BELOW_ZERO_RETROGEN`.
pub(super) fn below_zero_biomes(packs: &LoadedPacks, biomes: &BiomeRegistry) -> Vec<BiomeId> {
    let tag = soulshale_data::tags::biome::GENERATED_IN_BELOW_ZERO_RETROGEN.name();
    packs
        .tags(names::registry::WORLDGEN_BIOME)
        .and_then(|tags| tags.get(tag))
        .into_iter()
        .flatten()
        .filter_map(|name| biomes.id_of(name))
        .collect()
}

impl TerrainGenerator {
    /// [`Self::generate_biomes_blended`] for a chunk of an older version: only below Y 0, and
    /// there only the underground biomes; the rest follows its old biomes.
    pub fn generate_biomes_below(
        &self,
        chunk: &mut ProtoChunk,
        blender: Option<&crate::blending::Blender>,
    ) {
        let old = chunk.noise_biome_sections().to_vec();
        self.generate_biomes_blended(chunk, blender);
        chunk.keep_noise_biomes(&old, &self.below_zero_biomes);
    }

    /// Takes the chunk of an older version out of its terrain job, which then builds the terrain
    /// below Y 0 into an empty chunk; [`Self::join_below`] puts both together.
    pub fn split_below(&self, job: &mut TerrainJob) -> ProtoChunk {
        let mut deep = self.new_chunk(job.chunk.pos());
        deep.set_upgrading(Some(Vec::new()));
        deep.set_noise_biome_sections(job.chunk.noise_biome_sections().to_vec());
        std::mem::replace(&mut job.chunk, deep)
    }

    /// Puts the old chunk of [`Self::split_below`] back, with what the job built below it.
    pub fn join_below(&self, job: &mut TerrainJob, old: ProtoChunk, retrogen: &Retrogen) {
        let deep = std::mem::replace(&mut job.chunk, old);
        self.upscale_biomes(&mut job.chunk, &job.neighbours);
        job.chunk.fill_below(&deep, retrogen);
    }

    /// The corners the jobs of `batch` share with the chunks around, `None` if one builds only
    /// part of its height.
    pub(super) fn corners_for(&self, batch: &[TerrainJob]) -> Option<Arc<CornerCache>> {
        (!batch.iter().any(|job| job.chunk.is_upgrading())).then(|| Arc::clone(&self.corners))
    }
}
