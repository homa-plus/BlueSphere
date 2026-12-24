//! The `minecraft:debug` world type.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates and rounds like Java's primitive conversions"
)]

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{ChunkGenerator, WorldInfo};

/// `DebugLevelSource`: every block state in a grid at y 70 over a barrier floor at y 60.
#[derive(Debug)]
pub(super) struct DebugGenerator {
    world: WorldInfo,
}

impl DebugGenerator {
    /// `DebugLevelSource.GRID_WIDTH` and `GRID_HEIGHT`.
    fn grid() -> (i32, i32) {
        let count = soulshale_data::block::STATE_COUNT;
        let width = (count as f32).sqrt().ceil() as i32;
        let height = (count as f32 / width as f32).ceil() as i32;
        (width, height)
    }

    pub(super) fn new(world: &WorldInfo) -> Self {
        DebugGenerator {
            world: world.clone(),
        }
    }

    /// `DebugLevelSource.getBlockStateFor`.
    fn state_at(x: i32, z: i32) -> Option<u16> {
        if x <= 0 || z <= 0 || x % 2 == 0 || z % 2 == 0 {
            return None;
        }
        let (x, z) = (x / 2, z / 2);
        let (width, height) = Self::grid();
        if x > width || z > height {
            return None;
        }
        let index = usize::try_from(x.wrapping_mul(width).wrapping_add(z).unsigned_abs()).ok()?;
        (index < soulshale_data::block::STATE_COUNT)
            .then(|| u16::try_from(index).ok())
            .flatten()
    }
}

impl ChunkGenerator for DebugGenerator {
    fn new_chunk(&self, pos: ChunkPos) -> soulshale_chunk::ProtoChunk {
        let mut proto = soulshale_chunk::ProtoChunk::empty(pos, &self.world);
        let barrier = soulshale_data::block::ids::BARRIER.default_state().0;
        for z in 0..16u32 {
            for x in 0..16u32 {
                proto.chunk.set_block(x, 60, z, barrier);
                let world_x = pos.x.wrapping_mul(16).wrapping_add_unsigned(x);
                let world_z = pos.z.wrapping_mul(16).wrapping_add_unsigned(z);
                if let Some(state) = Self::state_at(world_x, world_z) {
                    proto.chunk.set_block(x, 70, z, state);
                }
            }
        }
        proto
    }

    fn generate(
        &self,
        _: soulshale_chunk::ChunkStatus,
        _: &mut [soulshale_chunk::ProtoChunk],
        _: &mut soulshale_chunk::slots::Neighbours<'_>,
    ) {
    }

    fn spawns_original_mobs(&self) -> bool {
        false
    }
}
