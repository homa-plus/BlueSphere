//! Swamp huts (`SwampHutStructure`, `SwampHutPiece`).

use serde_json::Value;
use soulshale_base::{BlockPos, ChunkPos, Direction};
use soulshale_chunk::HeightmapKind;
use soulshale_data::block::property::STAIRS_SHAPE;
use soulshale_data::block::values::StairsShape;
use soulshale_data::block::{BlockState, ids};
use soulshale_data::names;

use soulshale_nbt::Compound;

use crate::Error;
use crate::feature::region::entity_tag;
use crate::structure::piece::{PieceContext, random_horizontal_direction, with_facing};
use crate::structure::scattered::ScatteredPiece;
use crate::structure::structure::on_top_of_chunk_center;
use crate::structure::{
    GenerationContext, GenerationStub, PieceBase, StructureParser, StructurePiece, StructureType,
};
use crate::template::BoundingBox;

/// `SwampHutStructure`.
#[derive(Debug)]
pub struct SwampHutStructure;

impl StructureType for SwampHutStructure {
    fn parse(_json: &Value, _parser: &mut StructureParser<'_>) -> Result<Self, Error> {
        Ok(Self)
    }

    fn find_generation_point<'s>(
        &'s self,
        ctx: &mut GenerationContext<'_>,
    ) -> Option<GenerationStub<'s>> {
        on_top_of_chunk_center(ctx, HeightmapKind::WorldSurfaceWg, |builder, ctx| {
            let (x, z) = (ctx.chunk_pos.min_block_x(), ctx.chunk_pos.min_block_z());
            let direction = random_horizontal_direction(&mut ctx.random.random);
            builder.add_piece(Box::new(SwampHutPiece::new(x, z, direction)));
        })
    }
}

/// `SwampHutPiece` (`minecraft:tesh`).
#[derive(Clone, Debug)]
pub struct SwampHutPiece {
    pub scattered: ScatteredPiece,
}

/// `spawnedWitch`, in [`PieceBase::placed`].
const WITCH: u8 = 1;
/// `spawnedCat`.
const CAT: u8 = 2;

impl SwampHutPiece {
    /// `new SwampHutPiece(random, west, north)` with the direction already drawn.
    pub fn new(west: i32, north: i32, direction: Direction) -> Self {
        Self {
            scattered: ScatteredPiece::new(
                names::worldgen::structure_piece::TESH,
                west,
                64,
                north,
                7,
                7,
                9,
                direction,
            ),
        }
    }
}

impl StructurePiece for SwampHutPiece {
    fn base(&self) -> &PieceBase {
        &self.scattered.base
    }

    fn base_mut(&mut self) -> &mut PieceBase {
        &mut self.scattered.base
    }

    fn height_settled(&self) -> bool {
        self.scattered.height_position() >= 0
    }

    /// `addAdditionalSaveData`.
    fn additional_save_data(&self) -> Option<Compound> {
        let placed = &self.scattered.base.placed;
        Some(
            self.scattered
                .save_data()
                .with("Witch", placed.is_done(WITCH))
                .with("Cat", placed.is_done(CAT)),
        )
    }

    fn post_process(
        &self,
        ctx: &mut PieceContext<'_, '_>,
        chunk_bb: &mut BoundingBox,
        _chunk_pos: ChunkPos,
        _reference: BlockPos,
    ) {
        let level = &mut *ctx.level;
        let Some(scattered) = self
            .scattered
            .update_average_ground_height(level, chunk_bb, 0)
        else {
            return;
        };
        let own = Self { scattered };
        let planks = ids::SPRUCE_PLANKS.default_state();
        let log = ids::OAK_LOG.default_state();
        let fence = ids::OAK_FENCE.default_state();
        let bb: &BoundingBox = chunk_bb;
        own.generate_box(level, bb, 1, 1, 1, 5, 1, 7, planks, planks, false);
        own.generate_box(level, bb, 1, 4, 2, 5, 4, 7, planks, planks, false);
        own.generate_box(level, bb, 2, 1, 0, 4, 1, 0, planks, planks, false);
        own.generate_box(level, bb, 2, 2, 2, 3, 3, 2, planks, planks, false);
        own.generate_box(level, bb, 1, 2, 3, 1, 3, 6, planks, planks, false);
        own.generate_box(level, bb, 5, 2, 3, 5, 3, 6, planks, planks, false);
        own.generate_box(level, bb, 2, 2, 7, 4, 3, 7, planks, planks, false);
        own.generate_box(level, bb, 1, 0, 2, 1, 3, 2, log, log, false);
        own.generate_box(level, bb, 5, 0, 2, 5, 3, 2, log, log, false);
        own.generate_box(level, bb, 1, 0, 7, 1, 3, 7, log, log, false);
        own.generate_box(level, bb, 5, 0, 7, 5, 3, 7, log, log, false);
        own.place_block(level, fence, 2, 3, 2, bb);
        own.place_block(level, fence, 3, 3, 7, bb);
        own.place_block(level, BlockState::AIR, 1, 3, 4, bb);
        own.place_block(level, BlockState::AIR, 5, 3, 4, bb);
        own.place_block(level, BlockState::AIR, 5, 3, 5, bb);
        own.place_block(level, ids::POTTED_RED_MUSHROOM.default_state(), 1, 3, 5, bb);
        own.place_block(level, ids::CRAFTING_TABLE.default_state(), 3, 2, 6, bb);
        own.place_block(level, ids::CAULDRON.default_state(), 4, 2, 6, bb);
        own.place_block(level, fence, 1, 2, 1, bb);
        own.place_block(level, fence, 5, 2, 1, bb);
        let stairs = ids::SPRUCE_STAIRS.default_state();
        let north = with_facing(stairs, Direction::North);
        let east = with_facing(stairs, Direction::East);
        let west = with_facing(stairs, Direction::West);
        let south = with_facing(stairs, Direction::South);
        own.generate_box(level, bb, 0, 4, 1, 6, 4, 1, north, north, false);
        own.generate_box(level, bb, 0, 4, 2, 0, 4, 7, east, east, false);
        own.generate_box(level, bb, 6, 4, 2, 6, 4, 7, west, west, false);
        own.generate_box(level, bb, 0, 4, 8, 6, 4, 8, south, south, false);
        let shape = |state: BlockState, shape| state.set(STAIRS_SHAPE, shape);
        own.place_block(level, shape(north, StairsShape::OuterRight), 0, 4, 1, bb);
        own.place_block(level, shape(north, StairsShape::OuterLeft), 6, 4, 1, bb);
        own.place_block(level, shape(south, StairsShape::OuterLeft), 0, 4, 8, bb);
        own.place_block(level, shape(south, StairsShape::OuterRight), 6, 4, 8, bb);
        for z in [2, 7] {
            for x in [1, 5] {
                own.fill_column_down(level, log, x, -1, z, bb);
            }
        }
        // `spawnWitch` and `spawnCat`.
        let pos = own.world_pos(2, 2, 5);
        let (x, y, z) = (
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        let placed = &self.scattered.base.placed;
        if chunk_bb.is_inside(pos) && placed.set_done(WITCH) {
            level.add_entity(
                entity_tag(names::entity_type::WITCH, x, y, z).with("PersistenceRequired", true),
                true,
            );
        }
        if chunk_bb.is_inside(pos) && placed.set_done(CAT) {
            level.add_entity(
                entity_tag(names::entity_type::CAT, x, y, z).with("PersistenceRequired", true),
                true,
            );
        }
    }
}
