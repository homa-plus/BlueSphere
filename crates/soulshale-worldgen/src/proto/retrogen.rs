//! A chunk of a version whose overworld ended at Y 0: its steps build only what is missing below
//! ([`Retrogen`]), its own blocks, biomes and structures stay.

use soulshale_chunk::slots::Retrogen;
use soulshale_chunk::{BiomeId, Biomes, PalettedContainer};
use soulshale_data::block::{BlockState, ids};

use super::ProtoChunk;
use crate::structure::{StructureId, StructureStart};

/// The blocks replaced by deepslate at the old bottom end at this Y (`replaceOldBedrock`).
const OLD_BEDROCK_TOP: i32 = 4;

/// What the steps of such a chunk heed ([`ProtoChunk::set_upgrading`]).
#[derive(Clone, Debug)]
pub(super) struct Upgrading {
    /// The structures that start in the chunk's old terrain.
    old_structures: Vec<StructureId>,
}

impl ProtoChunk {
    /// Marks a chunk of an older version whose steps build only below its terrain
    /// (`isUpgrading`), with the structures that start in the old terrain; `None` ends that.
    pub fn set_upgrading(&mut self, old_structures: Option<Vec<StructureId>>) {
        self.upgrading =
            old_structures.map(|old_structures| Box::new(Upgrading { old_structures }));
    }

    /// Whether the steps build only below the chunk's terrain ([`Self::set_upgrading`]).
    pub(crate) fn is_upgrading(&self) -> bool {
        self.upgrading.is_some()
    }

    /// The Y above the highest block the terrain stage builds
    /// (`getHeightAccessorForGeneration`).
    pub(crate) fn terrain_top(&self) -> i32 {
        let top = self.max_y() + 1;
        if self.is_upgrading() {
            top.min(Retrogen::MAX_Y + 1)
        } else {
            top
        }
    }

    /// Whether `structure` starts in this chunk, also in its old terrain.
    pub(crate) fn has_start(&self, structure: StructureId) -> bool {
        self.start_for_structure(structure).is_some()
            || (self.upgrading.as_ref()).is_some_and(|u| u.old_structures.contains(&structure))
    }

    /// Whether the chunk takes a new start: one beside old terrain only if it lies whole below
    /// it (`ProtoChunk.setStartForStructure`).
    pub(super) fn may_hold(&self, start: &StructureStart) -> bool {
        let bb = start.bounding_box();
        !self.is_upgrading() || (bb.min_y() >= Retrogen::MIN_Y && bb.max_y() <= Retrogen::MAX_Y)
    }

    /// `RetroGen.getBiomeResolver`: gives back the noise biomes `old` had before the biomes step
    /// (one per section, or none) but where it found one of the underground biomes `below`
    /// below Y 0; the others there are those of the old terrain at Y 0.
    pub fn keep_noise_biomes(&mut self, old: &[PalettedContainer<Biomes>], below: &[BiomeId]) {
        let section_of = |y: i32| usize::try_from((y - self.min_y) >> 4).unwrap_or(0);
        let (first, zero) = (section_of(Retrogen::MIN_Y), section_of(Retrogen::MAX_Y + 1));
        let Some(bottom) = old.get(zero) else {
            return;
        };
        for (index, (biomes, old)) in self.noise_biomes.iter_mut().zip(old).enumerate() {
            if !(first..zero).contains(&index) {
                biomes.clone_from(old);
                continue;
            }
            let mut values = [0; 64];
            for (value, i) in values.iter_mut().zip(0u32..) {
                let (x, z, y) = (i & 3, (i >> 2) & 3, i >> 4);
                let new = biomes.get_at(x, y, z);
                *value = if below.contains(&new) {
                    new
                } else {
                    bottom.get_at(x, 0, z)
                };
            }
            *biomes = PalettedContainer::from_values(&values);
        }
    }

    /// The end of the terrain stage of an old chunk: the blocks `deep` got below Y 0, deepslate
    /// instead of the old bedrock, and no floor where the old one had holes
    /// (`ChunkStatusTasks.buildTerrain`). Nothing else changes.
    pub fn fill_below(&mut self, deep: &ProtoChunk, retrogen: &Retrogen) {
        let bottom = Retrogen::MIN_Y.max(self.min_y);
        let top = Retrogen::MAX_Y.min(self.max_y());
        let (x0, z0) = (self.pos.x << 4, self.pos.z << 4);
        for column in 0..256 {
            let (x, z) = (x0 + (column & 15), z0 + (column >> 4));
            let hole =
                retrogen.has_bedrock_hole((x & 15).cast_unsigned(), (z & 15).cast_unsigned());
            for y in bottom..=top {
                let state = if hole {
                    BlockState::AIR
                } else {
                    deep.block(x, y, z)
                };
                if hole || state != BlockState::AIR {
                    self.set_block_raw(x, y, z, state);
                }
            }
            for y in (top + 1).max(self.min_y)..=OLD_BEDROCK_TOP.min(self.max_y()) {
                if self.block(x, y, z) == ids::BEDROCK.default_state() {
                    self.set_block_raw(x, y, z, ids::DEEPSLATE.default_state());
                }
            }
        }
        for &(x, y, z) in deep.post_processing() {
            if (bottom..=top).contains(&y) {
                self.mark_post_processing(x, y, z);
            }
        }
        self.finish_terrain();
    }
}
