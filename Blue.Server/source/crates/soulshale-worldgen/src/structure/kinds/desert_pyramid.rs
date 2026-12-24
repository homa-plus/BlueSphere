//! Desert pyramids (`DesertPyramidStructure`, `DesertPyramidPiece`).

use arc_swap::ArcSwap;
use serde_json::Value;
use soulshale_base::jcast;
use soulshale_base::random::{LegacyRandom, PositionalRandomFactory, RandomSource};
use soulshale_base::{BlockPos, ChunkPos, Direction};
use soulshale_data::block::{BlockState, ids};
use soulshale_data::names;

use soulshale_nbt::Compound;

use crate::Error;
use crate::feature::WorldGenRegion;
use crate::structure::piece::{
    HORIZONTAL, PieceContext, create_bounding_box, data_2d, random_horizontal_direction,
    set_loot_table, with_facing,
};
use crate::structure::scattered::ScatteredPiece;
use crate::structure::structure::single_piece_generation_point;
use crate::structure::{
    GenerationContext, GenerationStub, PieceBase, StructureParser, StructurePiece, StructureType,
};
use crate::template::transform::rotate_state;
use crate::template::{BoundingBox, Rotation};

/// `BuiltInLootTables.DESERT_PYRAMID`.
const CHEST_LOOT: &str = names::loot_table::CHESTS_DESERT_PYRAMID;
/// `BuiltInLootTables.DESERT_PYRAMID_ARCHAEOLOGY`.
const ARCHAEOLOGY_LOOT: &str = names::loot_table::ARCHAEOLOGY_DESERT_PYRAMID;

/// `DesertPyramidStructure` (a `SinglePieceStructure` of 21×21).
#[derive(Debug)]
pub struct DesertPyramidStructure;

impl StructureType for DesertPyramidStructure {
    fn parse(_json: &Value, _parser: &mut StructureParser<'_>) -> Result<Self, Error> {
        Ok(Self)
    }

    fn find_generation_point<'s>(
        &'s self,
        ctx: &mut GenerationContext<'_>,
    ) -> Option<GenerationStub<'s>> {
        single_piece_generation_point(ctx, 21, 21, |random, x, z| {
            let direction = random_horizontal_direction(&mut random.random);
            Box::new(DesertPyramidPiece::new(x, z, direction))
        })
    }

    /// `afterPlace`: suspicious sand at a few of the cellar's sand positions and the
    /// collapsed roof position.
    fn after_place(
        &self,
        ctx: &mut PieceContext<'_, '_>,
        chunk_bb: &BoundingBox,
        _chunk_pos: ChunkPos,
        pieces: &[Box<dyn StructurePiece>],
    ) {
        // `SortedArraySet.create(Vec3i::compareTo)`: y, then z, then x.
        let mut unique: Vec<BlockPos> = Vec::new();
        for piece in pieces {
            if let Some(pyramid) = (**piece).downcast_ref::<DesertPyramidPiece>() {
                pyramid.add_suspicious_sand(&mut unique);
                if pyramid.scattered.base.placed.settled().is_some() {
                    let roof = pyramid.random_collapsed_roof_pos(ctx.level.seed());
                    place_suspicious_sand(ctx.level, chunk_bb, roof);
                }
            }
        }
        unique.sort_by_key(|p| (p.y, p.z, p.x));
        unique.dedup();
        let center = create_bounding_box(pieces).map_or(BlockPos::ZERO, |bb| bb.center());
        let mut positional = LegacyRandom::new(ctx.level.seed())
            .fork_positional()
            .at(center.x, center.y, center.z);
        // `Util.shuffle(list, random)`.
        let mut shuffled = unique.clone();
        for i in (2..=shuffled.len()).rev() {
            let swap = jcast::index(positional.next_int_bounded(jcast::len(i)));
            shuffled.swap(i - 1, swap);
        }
        let mut to_place = unique
            .len()
            .min(jcast::index(positional.next_int_between(5, 8)));
        for pos in shuffled {
            if to_place > 0 {
                to_place -= 1;
                place_suspicious_sand(ctx.level, chunk_bb, pos);
            } else if chunk_bb.is_inside(pos) {
                ctx.level.set_block(pos, ids::SAND.default_state(), 2);
            }
        }
    }
}

/// `DesertPyramidStructure.placeSuspiciousSand(chunkBB, level, pos)`.
fn place_suspicious_sand(level: &mut WorldGenRegion<'_>, chunk_bb: &BoundingBox, pos: BlockPos) {
    if !chunk_bb.is_inside(pos) {
        return;
    }
    level.set_block(pos, ids::SUSPICIOUS_SAND.default_state(), 2);
    if level.block_entity_id(pos) == Some(names::block_entity_type::BRUSHABLE_BLOCK) {
        set_loot_table(level, pos, ARCHAEOLOGY_LOOT, pos.as_long());
    }
}

/// `DesertPyramidPiece` (`minecraft:tedp`).
#[derive(Debug)]
pub struct DesertPyramidPiece {
    pub scattered: ScatteredPiece,
    /// The heights (lowest block of the box) the piece was placed at: one, but where the ground
    /// is below zero it settles again in every chunk. Vanilla's
    /// `potentialSuspiciousSandWorldPositions` are the cellar's at each of them.
    placed_at: ArcSwap<Vec<i32>>,
}

impl Clone for DesertPyramidPiece {
    fn clone(&self) -> Self {
        Self {
            scattered: self.scattered.clone(),
            placed_at: ArcSwap::new(self.placed_at.load_full()),
        }
    }
}

/// `hasPlacedChest[index]`, in [`PieceBase::placed`]; `index` is `Direction.get2DDataValue`.
fn chest(index: usize) -> u8 {
    1 << index
}

/// `roomCenter` of the cellar.
const CELLAR: BlockPos = BlockPos::new(16, -4, 13);

impl DesertPyramidPiece {
    /// `new DesertPyramidPiece(random, west, north)` with the direction already drawn.
    pub fn new(west: i32, north: i32, direction: Direction) -> Self {
        Self {
            scattered: ScatteredPiece::new(
                names::worldgen::structure_piece::TEDP,
                west,
                64,
                north,
                21,
                15,
                21,
                direction,
            ),
            placed_at: ArcSwap::default(),
        }
    }

    /// `addCellar(level, chunkBB)`.
    fn add_cellar(&self, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        self.add_cellar_stairs(CELLAR, level, bb);
        self.add_cellar_room(CELLAR, level, bb);
    }

    /// `addCellarStairs(roomCenter, level, chunkBB)`.
    fn add_cellar_stairs(&self, room: BlockPos, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        let (x, y, z) = (room.x, room.y, room.z);
        let stairs = rotate_state(
            ids::SANDSTONE_STAIRS.default_state(),
            Rotation::Counterclockwise90,
        );
        self.place_block(level, stairs, 13, -1, 17, bb);
        self.place_block(level, stairs, 14, -2, 17, bb);
        self.place_block(level, stairs, 15, -3, 17, bb);
        let sand = ids::SAND.default_state();
        let sandstone = ids::SANDSTONE.default_state();
        let variant = level.random().next_boolean();
        self.place_block(level, sand, x - 4, y + 4, z + 4, bb);
        self.place_block(level, sand, x - 3, y + 4, z + 4, bb);
        self.place_block(level, sand, x - 2, y + 4, z + 4, bb);
        self.place_block(level, sand, x - 1, y + 4, z + 4, bb);
        self.place_block(level, sand, x, y + 4, z + 4, bb);
        self.place_block(level, sand, x - 2, y + 3, z + 4, bb);
        self.place_block(
            level,
            if variant { sand } else { sandstone },
            x - 1,
            y + 3,
            z + 4,
            bb,
        );
        self.place_block(
            level,
            if variant { sandstone } else { sand },
            x,
            y + 3,
            z + 4,
            bb,
        );
        self.place_block(level, sand, x - 1, y + 2, z + 4, bb);
        self.place_block(level, sandstone, x, y + 2, z + 4, bb);
        self.place_block(level, sand, x, y + 1, z + 4, bb);
    }

    /// `addCellarRoom`, part 1: the walls around the room (two rings, at `y + 1` and `y + 2`).
    fn add_cellar_room_walls(
        &self,
        room: BlockPos,
        level: &mut WorldGenRegion<'_>,
        bb: &BoundingBox,
    ) {
        let (x, y, z) = (room.x, room.y, room.z);
        let cut = ids::CUT_SANDSTONE.default_state();
        let chiseled = ids::CHISELED_SANDSTONE.default_state();
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 1,
            z - 3,
            x - 3,
            y + 1,
            z + 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x + 3,
            y + 1,
            z - 3,
            x + 3,
            y + 1,
            z + 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 1,
            z - 3,
            x + 3,
            y + 1,
            z - 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 1,
            z + 3,
            x + 3,
            y + 1,
            z + 3,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 2,
            z - 3,
            x - 3,
            y + 2,
            z + 2,
            chiseled,
            chiseled,
            true,
        );
        self.generate_box(
            level,
            bb,
            x + 3,
            y + 2,
            z - 3,
            x + 3,
            y + 2,
            z + 2,
            chiseled,
            chiseled,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 2,
            z - 3,
            x + 3,
            y + 2,
            z - 2,
            chiseled,
            chiseled,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            y + 2,
            z + 3,
            x + 3,
            y + 2,
            z + 3,
            chiseled,
            chiseled,
            true,
        );
    }

    /// `addCellarRoom(roomCenter, level, chunkBB)`.
    fn add_cellar_room(&self, room: BlockPos, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        let (x, y, z) = (room.x, room.y, room.z);
        let cut = ids::CUT_SANDSTONE.default_state();
        let chiseled = ids::CHISELED_SANDSTONE.default_state();
        self.add_cellar_room_walls(room, level, bb);
        self.generate_box(
            level,
            bb,
            x - 3,
            -1,
            z - 3,
            x - 3,
            -1,
            z + 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x + 3,
            -1,
            z - 3,
            x + 3,
            -1,
            z + 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            -1,
            z - 3,
            x + 3,
            -1,
            z - 2,
            cut,
            cut,
            true,
        );
        self.generate_box(
            level,
            bb,
            x - 3,
            -1,
            z + 3,
            x + 3,
            -1,
            z + 3,
            cut,
            cut,
            true,
        );
        self.place_collapsed_roof(level, bb, x - 2, y + 4, z - 2, x + 2, z + 2);
        let orange = ids::ORANGE_TERRACOTTA.default_state();
        let blue = ids::BLUE_TERRACOTTA.default_state();
        self.place_block(level, blue, x, y, z, bb);
        self.place_block(level, orange, x + 1, y, z - 1, bb);
        self.place_block(level, orange, x + 1, y, z + 1, bb);
        self.place_block(level, orange, x - 1, y, z - 1, bb);
        self.place_block(level, orange, x - 1, y, z + 1, bb);
        self.place_block(level, orange, x + 2, y, z, bb);
        self.place_block(level, orange, x - 2, y, z, bb);
        self.place_block(level, orange, x, y, z + 2, bb);
        self.place_block(level, orange, x, y, z - 2, bb);
        self.place_block(level, orange, x + 3, y, z, bb);
        self.place_block(level, cut, x + 4, y + 1, z, bb);
        self.place_block(level, chiseled, x + 4, y + 2, z, bb);
        self.place_block(level, orange, x - 3, y, z, bb);
        self.place_block(level, cut, x - 4, y + 1, z, bb);
        self.place_block(level, chiseled, x - 4, y + 2, z, bb);
        self.place_block(level, orange, x, y, z + 3, bb);
        self.place_block(level, orange, x, y, z - 3, bb);
        self.place_block(level, cut, x, y + 1, z - 4, bb);
        self.place_block(level, chiseled, x, -2, z - 4, bb);
    }

    /// The positions `placeSand` and `placeSandBox` collect in `addCellarRoom`, for every height
    /// the piece was placed at.
    fn add_suspicious_sand(&self, out: &mut Vec<BlockPos>) {
        let BlockPos { x, y, z } = CELLAR;
        for &min_y in self.placed_at.load().iter() {
            let mut base = self.scattered.base.clone();
            let dy = min_y - base.bounding_box.min_y();
            base.bounding_box.translate(0, dy, 0);
            for dy in 1..=3 {
                for dx in -2..=2 {
                    out.extend((-2..=2).map(|dz| base.world_pos(x + dx, y + dy, z + dz)));
                }
            }
            for (dx, dz) in [(3, 0), (-3, 0), (0, 3), (0, -3)] {
                out.extend([1, 2].map(|dy| base.world_pos(x + dx, y + dy, z + dz)));
            }
        }
    }

    /// `randomCollapsedRoofPos` (`placeCollapsedRoof` over the cellar) where the piece stands.
    fn random_collapsed_roof_pos(&self, seed: i64) -> BlockPos {
        let mut base = self.scattered.base.clone();
        base.bounding_box = base.bounding_box();
        let (x0, x1) = (CELLAR.x - 2, CELLAR.x + 2);
        let (z0, z1) = (CELLAR.z - 2, CELLAR.z + 2);
        let y = CELLAR.y + 4;
        let corner = base.world_pos(x0, y, z0);
        let mut random = LegacyRandom::new(seed)
            .fork_positional()
            .at(corner.x, corner.y, corner.z);
        let roof_x = random.next_int_between_inclusive(x0, x1);
        let roof_z = random.next_int_between_inclusive(z0, z1);
        base.world_pos(roof_x, y, roof_z)
    }

    /// `placeCollapsedRoof(level, chunkBB, x0, y0, z0, x1, z1)`.
    #[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
    fn place_collapsed_roof(
        &self,
        level: &mut WorldGenRegion<'_>,
        bb: &BoundingBox,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        z1: i32,
    ) {
        for x in x0..=x1 {
            for z in z0..=z1 {
                // `placeCollapsedRoofPiece`.
                let state = if level.random().next_float() < 0.33 {
                    ids::SANDSTONE.default_state()
                } else {
                    ids::SAND.default_state()
                };
                self.place_block(level, state, x, y0, z, bb);
            }
        }
    }

    /// `postProcess`, part 1: the stepped body, the corner towers and the entrance.
    fn build_base_and_towers(&self, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        let (w, d) = (self.scattered.width, self.scattered.depth);
        let sandstone = ids::SANDSTONE.default_state();
        let cut = ids::CUT_SANDSTONE.default_state();
        let air = BlockState::AIR;
        self.generate_box(
            level,
            bb,
            0,
            -4,
            0,
            w - 1,
            0,
            d - 1,
            sandstone,
            sandstone,
            false,
        );
        for p in 1..=9 {
            self.generate_box(
                level,
                bb,
                p,
                p,
                p,
                w - 1 - p,
                p,
                d - 1 - p,
                sandstone,
                sandstone,
                false,
            );
            self.generate_box(
                level,
                bb,
                p + 1,
                p,
                p + 1,
                w - 2 - p,
                p,
                d - 2 - p,
                air,
                air,
                false,
            );
        }
        for x in 0..w {
            for z in 0..d {
                self.fill_column_down(level, sandstone, x, -5, z, bb);
            }
        }
        let stairs = ids::SANDSTONE_STAIRS.default_state();
        let north = with_facing(stairs, Direction::North);
        let south = with_facing(stairs, Direction::South);
        let east = with_facing(stairs, Direction::East);
        let west = with_facing(stairs, Direction::West);
        self.generate_box(level, bb, 0, 0, 0, 4, 9, 4, sandstone, air, false);
        self.generate_box(level, bb, 1, 10, 1, 3, 10, 3, sandstone, sandstone, false);
        self.place_block(level, north, 2, 10, 0, bb);
        self.place_block(level, south, 2, 10, 4, bb);
        self.place_block(level, east, 0, 10, 2, bb);
        self.place_block(level, west, 4, 10, 2, bb);
        self.generate_box(level, bb, w - 5, 0, 0, w - 1, 9, 4, sandstone, air, false);
        self.generate_box(
            level,
            bb,
            w - 4,
            10,
            1,
            w - 2,
            10,
            3,
            sandstone,
            sandstone,
            false,
        );
        self.place_block(level, north, w - 3, 10, 0, bb);
        self.place_block(level, south, w - 3, 10, 4, bb);
        self.place_block(level, east, w - 5, 10, 2, bb);
        self.place_block(level, west, w - 1, 10, 2, bb);
        self.generate_box(level, bb, 8, 0, 0, 12, 4, 4, sandstone, air, false);
        self.generate_box(level, bb, 9, 1, 0, 11, 3, 4, air, air, false);
        self.place_block(level, cut, 9, 1, 1, bb);
        self.place_block(level, cut, 9, 2, 1, bb);
        self.place_block(level, cut, 9, 3, 1, bb);
        self.place_block(level, cut, 10, 3, 1, bb);
        self.place_block(level, cut, 11, 3, 1, bb);
        self.place_block(level, cut, 11, 2, 1, bb);
        self.place_block(level, cut, 11, 1, 1, bb);
        self.generate_box(level, bb, 4, 1, 1, 8, 3, 3, sandstone, air, false);
        self.generate_box(level, bb, 4, 1, 2, 8, 2, 2, air, air, false);
        self.generate_box(level, bb, 12, 1, 1, 16, 3, 3, sandstone, air, false);
        self.generate_box(level, bb, 12, 1, 2, 16, 2, 2, air, air, false);
    }

    /// `postProcess`, part 2: the hall, the side corridors and the floor pattern.
    fn build_interior(&self, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        let (w, d) = (self.scattered.width, self.scattered.depth);
        let sandstone = ids::SANDSTONE.default_state();
        let cut = ids::CUT_SANDSTONE.default_state();
        let chiseled = ids::CHISELED_SANDSTONE.default_state();
        let orange = ids::ORANGE_TERRACOTTA.default_state();
        let blue = ids::BLUE_TERRACOTTA.default_state();
        let air = BlockState::AIR;
        let stairs = ids::SANDSTONE_STAIRS.default_state();
        let north = with_facing(stairs, Direction::North);
        let east = with_facing(stairs, Direction::East);
        let west = with_facing(stairs, Direction::West);
        self.generate_box(
            level,
            bb,
            5,
            4,
            5,
            w - 6,
            4,
            d - 6,
            sandstone,
            sandstone,
            false,
        );
        self.generate_box(level, bb, 9, 4, 9, 11, 4, 11, air, air, false);
        self.generate_box(level, bb, 8, 1, 8, 8, 3, 8, cut, cut, false);
        self.generate_box(level, bb, 12, 1, 8, 12, 3, 8, cut, cut, false);
        self.generate_box(level, bb, 8, 1, 12, 8, 3, 12, cut, cut, false);
        self.generate_box(level, bb, 12, 1, 12, 12, 3, 12, cut, cut, false);
        self.generate_box(level, bb, 1, 1, 5, 4, 4, 11, sandstone, sandstone, false);
        self.generate_box(
            level,
            bb,
            w - 5,
            1,
            5,
            w - 2,
            4,
            11,
            sandstone,
            sandstone,
            false,
        );
        self.generate_box(level, bb, 6, 7, 9, 6, 7, 11, sandstone, sandstone, false);
        self.generate_box(
            level,
            bb,
            w - 7,
            7,
            9,
            w - 7,
            7,
            11,
            sandstone,
            sandstone,
            false,
        );
        self.generate_box(level, bb, 5, 5, 9, 5, 7, 11, cut, cut, false);
        self.generate_box(level, bb, w - 6, 5, 9, w - 6, 7, 11, cut, cut, false);
        self.place_block(level, air, 5, 5, 10, bb);
        self.place_block(level, air, 5, 6, 10, bb);
        self.place_block(level, air, 6, 6, 10, bb);
        self.place_block(level, air, w - 6, 5, 10, bb);
        self.place_block(level, air, w - 6, 6, 10, bb);
        self.place_block(level, air, w - 7, 6, 10, bb);
        self.generate_box(level, bb, 2, 4, 4, 2, 6, 4, air, air, false);
        self.generate_box(level, bb, w - 3, 4, 4, w - 3, 6, 4, air, air, false);
        self.place_block(level, north, 2, 4, 5, bb);
        self.place_block(level, north, 2, 3, 4, bb);
        self.place_block(level, north, w - 3, 4, 5, bb);
        self.place_block(level, north, w - 3, 3, 4, bb);
        self.generate_box(level, bb, 1, 1, 3, 2, 2, 3, sandstone, sandstone, false);
        self.generate_box(
            level,
            bb,
            w - 3,
            1,
            3,
            w - 2,
            2,
            3,
            sandstone,
            sandstone,
            false,
        );
        self.place_block(level, sandstone, 1, 1, 2, bb);
        self.place_block(level, sandstone, w - 2, 1, 2, bb);
        let slab = ids::SANDSTONE_SLAB.default_state();
        self.place_block(level, slab, 1, 2, 2, bb);
        self.place_block(level, slab, w - 2, 2, 2, bb);
        self.place_block(level, west, 2, 1, 2, bb);
        self.place_block(level, east, w - 3, 1, 2, bb);
        self.generate_box(level, bb, 4, 3, 5, 4, 3, 17, sandstone, sandstone, false);
        self.generate_box(
            level,
            bb,
            w - 5,
            3,
            5,
            w - 5,
            3,
            17,
            sandstone,
            sandstone,
            false,
        );
        self.generate_box(level, bb, 3, 1, 5, 4, 2, 16, air, air, false);
        self.generate_box(level, bb, w - 6, 1, 5, w - 5, 2, 16, air, air, false);
        for z in (5..=17).step_by(2) {
            self.place_block(level, cut, 4, 1, z, bb);
            self.place_block(level, chiseled, 4, 2, z, bb);
            self.place_block(level, cut, w - 5, 1, z, bb);
            self.place_block(level, chiseled, w - 5, 2, z, bb);
        }
        for (x, z) in [
            (10, 7),
            (10, 8),
            (9, 9),
            (11, 9),
            (8, 10),
            (12, 10),
            (7, 10),
            (13, 10),
            (9, 11),
            (11, 11),
            (10, 12),
            (10, 13),
        ] {
            self.place_block(level, orange, x, 0, z, bb);
        }
        self.place_block(level, blue, 10, 0, 10, bb);
    }

    /// `postProcess`, part 3: the tower and entrance facades.
    fn build_facades(&self, level: &mut WorldGenRegion<'_>, bb: &BoundingBox) {
        let w = self.scattered.width;
        let cut = ids::CUT_SANDSTONE.default_state();
        let chiseled = ids::CHISELED_SANDSTONE.default_state();
        let orange = ids::ORANGE_TERRACOTTA.default_state();
        let air = BlockState::AIR;
        for x in [0, w - 1] {
            self.place_block(level, cut, x, 2, 1, bb);
            self.place_block(level, orange, x, 2, 2, bb);
            self.place_block(level, cut, x, 2, 3, bb);
            self.place_block(level, cut, x, 3, 1, bb);
            self.place_block(level, orange, x, 3, 2, bb);
            self.place_block(level, cut, x, 3, 3, bb);
            self.place_block(level, orange, x, 4, 1, bb);
            self.place_block(level, chiseled, x, 4, 2, bb);
            self.place_block(level, orange, x, 4, 3, bb);
            self.place_block(level, cut, x, 5, 1, bb);
            self.place_block(level, orange, x, 5, 2, bb);
            self.place_block(level, cut, x, 5, 3, bb);
            self.place_block(level, orange, x, 6, 1, bb);
            self.place_block(level, chiseled, x, 6, 2, bb);
            self.place_block(level, orange, x, 6, 3, bb);
            self.place_block(level, orange, x, 7, 1, bb);
            self.place_block(level, orange, x, 7, 2, bb);
            self.place_block(level, orange, x, 7, 3, bb);
            self.place_block(level, cut, x, 8, 1, bb);
            self.place_block(level, cut, x, 8, 2, bb);
            self.place_block(level, cut, x, 8, 3, bb);
        }
        for x in [2, w - 3] {
            self.place_block(level, cut, x - 1, 2, 0, bb);
            self.place_block(level, orange, x, 2, 0, bb);
            self.place_block(level, cut, x + 1, 2, 0, bb);
            self.place_block(level, cut, x - 1, 3, 0, bb);
            self.place_block(level, orange, x, 3, 0, bb);
            self.place_block(level, cut, x + 1, 3, 0, bb);
            self.place_block(level, orange, x - 1, 4, 0, bb);
            self.place_block(level, chiseled, x, 4, 0, bb);
            self.place_block(level, orange, x + 1, 4, 0, bb);
            self.place_block(level, cut, x - 1, 5, 0, bb);
            self.place_block(level, orange, x, 5, 0, bb);
            self.place_block(level, cut, x + 1, 5, 0, bb);
            self.place_block(level, orange, x - 1, 6, 0, bb);
            self.place_block(level, chiseled, x, 6, 0, bb);
            self.place_block(level, orange, x + 1, 6, 0, bb);
            self.place_block(level, orange, x - 1, 7, 0, bb);
            self.place_block(level, orange, x, 7, 0, bb);
            self.place_block(level, orange, x + 1, 7, 0, bb);
            self.place_block(level, cut, x - 1, 8, 0, bb);
            self.place_block(level, cut, x, 8, 0, bb);
            self.place_block(level, cut, x + 1, 8, 0, bb);
        }
        self.generate_box(level, bb, 8, 4, 0, 12, 6, 0, cut, cut, false);
        self.place_block(level, air, 8, 6, 0, bb);
        self.place_block(level, air, 12, 6, 0, bb);
        self.place_block(level, orange, 9, 5, 0, bb);
        self.place_block(level, chiseled, 10, 5, 0, bb);
        self.place_block(level, orange, 11, 5, 0, bb);
    }
}

impl StructurePiece for DesertPyramidPiece {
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
        let mut tag = self.scattered.save_data();
        for i in 0..4 {
            let placed = self.scattered.base.placed.is_done(chest(i));
            tag.insert(format!("hasPlacedChest{i}"), placed);
        }
        Some(tag)
    }

    fn post_process(
        &self,
        ctx: &mut PieceContext<'_, '_>,
        chunk_bb: &mut BoundingBox,
        _chunk_pos: ChunkPos,
        _reference: BlockPos,
    ) {
        let offset = -ctx.random.next_int_bounded(3);
        let Some(scattered) = self
            .scattered
            .update_height_position_to_lowest_ground_height(ctx.level, offset)
        else {
            return;
        };
        let min_y = scattered.base.bounding_box.min_y();
        if !self.placed_at.load().contains(&min_y) {
            self.placed_at.rcu(|heights| {
                let mut heights = Vec::clone(heights);
                if !heights.contains(&min_y) {
                    heights.push(min_y);
                }
                heights
            });
        }
        let own = Self {
            scattered,
            placed_at: ArcSwap::default(),
        };
        own.place(ctx, chunk_bb);
        self.scattered
            .base
            .placed
            .add_done(&own.scattered.base.placed);
    }
}

impl DesertPyramidPiece {
    /// `postProcess` of the settled piece.
    fn place(&self, ctx: &mut PieceContext<'_, '_>, bb: &BoundingBox) {
        let level = &mut *ctx.level;
        let random = &mut *ctx.random;
        self.build_base_and_towers(level, bb);
        self.build_interior(level, bb);
        self.build_facades(level, bb);
        let sandstone = ids::SANDSTONE.default_state();
        let cut = ids::CUT_SANDSTONE.default_state();
        let chiseled = ids::CHISELED_SANDSTONE.default_state();
        let air = BlockState::AIR;
        self.generate_box(level, bb, 8, -14, 8, 12, -11, 12, cut, cut, false);
        self.generate_box(level, bb, 8, -10, 8, 12, -10, 12, chiseled, chiseled, false);
        self.generate_box(level, bb, 8, -9, 8, 12, -9, 12, cut, cut, false);
        self.generate_box(level, bb, 8, -8, 8, 12, -1, 12, sandstone, sandstone, false);
        self.generate_box(level, bb, 9, -11, 9, 11, -1, 11, air, air, false);
        self.place_block(
            level,
            ids::STONE_PRESSURE_PLATE.default_state(),
            10,
            -11,
            10,
            bb,
        );
        self.generate_box(
            level,
            bb,
            9,
            -13,
            9,
            11,
            -13,
            11,
            ids::TNT.default_state(),
            air,
            false,
        );
        self.place_block(level, air, 8, -11, 10, bb);
        self.place_block(level, air, 8, -10, 10, bb);
        self.place_block(level, chiseled, 7, -10, 10, bb);
        self.place_block(level, cut, 7, -11, 10, bb);
        self.place_block(level, air, 12, -11, 10, bb);
        self.place_block(level, air, 12, -10, 10, bb);
        self.place_block(level, chiseled, 13, -10, 10, bb);
        self.place_block(level, cut, 13, -11, 10, bb);
        self.place_block(level, air, 10, -11, 8, bb);
        self.place_block(level, air, 10, -10, 8, bb);
        self.place_block(level, chiseled, 10, -10, 7, bb);
        self.place_block(level, cut, 10, -11, 7, bb);
        self.place_block(level, air, 10, -11, 12, bb);
        self.place_block(level, air, 10, -10, 12, bb);
        self.place_block(level, chiseled, 10, -10, 13, bb);
        self.place_block(level, cut, 10, -11, 13, bb);
        for direction in HORIZONTAL {
            let bit = chest(data_2d(direction));
            let placed = &self.scattered.base.placed;
            let [sx, _, sz] = direction.normal();
            if !placed.is_done(bit)
                && self.create_chest(level, bb, random, 10 + sx * 2, -11, 10 + sz * 2, CHEST_LOOT)
            {
                placed.set_done(bit);
            }
        }
        self.add_cellar(level, bb);
    }
}
