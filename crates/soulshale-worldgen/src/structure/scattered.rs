//! `ScatteredFeaturePiece`: the single-piece temples (swamp hut, desert pyramid, jungle
//! temple) that settle on the ground the first time they are placed.

use soulshale_base::{BlockPos, Direction};
use soulshale_chunk::HeightmapKind;
use soulshale_nbt::Compound;

use super::piece::{PieceBase, make_bounding_box};
use super::placed::Settled;
use crate::feature::region::WorldGenRegion;
use crate::template::BoundingBox;

/// The state of Vanilla's `ScatteredFeaturePiece`.
#[derive(Clone, Debug)]
pub struct ScatteredPiece {
    pub base: PieceBase,
    pub width: i32,
    pub height: i32,
    pub depth: i32,
}

impl ScatteredPiece {
    /// `new ScatteredFeaturePiece(type, west, floor, north, width, height, depth, direction)`.
    #[allow(clippy::too_many_arguments, reason = "one parameter per field")]
    pub fn new(
        kind: &'static str,
        west: i32,
        floor: i32,
        north: i32,
        width: i32,
        height: i32,
        depth: i32,
        direction: Direction,
    ) -> Self {
        let bounding_box = make_bounding_box(west, floor, north, direction, width, height, depth);
        let mut base = PieceBase::new(kind, 0, bounding_box);
        base.set_orientation(Some(direction));
        Self {
            base,
            width,
            height,
            depth,
        }
    }

    /// `heightPosition`: -1 until the piece settled.
    pub fn height_position(&self) -> i32 {
        self.base.placed.settled().map_or(-1, |at| at.height)
    }

    /// This piece where it stands with `heightPosition` at `height()`, `offset` blocks above
    /// the ground, unless it settled before; a negative height counts as not settled, as in
    /// Vanilla. `None` without a height.
    ///
    /// It is a copy, which no other thread settles again while it is placed; hand what it
    /// placed only once back with [`Placed::add_done`](super::placed::Placed::add_done).
    fn settle(&self, offset: i32, height: impl FnOnce() -> Option<i32>) -> Option<Self> {
        let keeps = |at: Settled| at.height >= 0;
        let at = if let Some(at) = self.base.placed.settled().filter(|&at| keeps(at)) {
            at
        } else {
            let height = height()?;
            let min_y = height + offset;
            let at = Settled { min_y, height };
            self.base.placed.settle_once(at, keeps).0
        };
        let mut own = self.clone();
        own.base.placed.settle(at);
        own.base.bounding_box = own.base.bounding_box();
        Some(own)
    }

    /// `ScatteredFeaturePiece.addAdditionalSaveData`: `Width`, `Height`, `Depth`, `HPos`.
    pub fn save_data(&self) -> Compound {
        Compound::new()
            .with("Width", self.width)
            .with("Height", self.height)
            .with("Depth", self.depth)
            .with("HPos", self.height_position())
    }

    /// `updateAverageGroundHeight(level, chunkBB, offset)`: settles the piece on the average
    /// `MOTION_BLOCKING_NO_LEAVES` height of its columns inside `chunk_bb`; returns the piece
    /// where it stands (see [`Self::settle`]), `None` when it has no column there.
    pub fn update_average_ground_height(
        &self,
        level: &WorldGenRegion<'_>,
        chunk_bb: &BoundingBox,
        offset: i32,
    ) -> Option<Self> {
        self.settle(offset, || {
            let bb = self.base.bounding_box;
            let mut total = 0;
            let mut count = 0;
            for z in bb.min_z()..=bb.max_z() {
                for x in bb.min_x()..=bb.max_x() {
                    if chunk_bb.is_inside(BlockPos::new(x, 64, z)) {
                        total += level.height_at(HeightmapKind::MotionBlockingNoLeaves, x, z);
                        count += 1;
                    }
                }
            }
            (count != 0).then(|| total / count)
        })
    }

    /// `updateHeightPositionToLowestGroundHeight(level, offset)`: settles the piece on the
    /// lowest `MOTION_BLOCKING_NO_LEAVES` height of all its columns; returns the piece
    /// where it stands (see [`Self::settle`]).
    pub fn update_height_position_to_lowest_ground_height(
        &self,
        level: &WorldGenRegion<'_>,
        offset: i32,
    ) -> Option<Self> {
        self.settle(offset, || {
            let bb = self.base.bounding_box;
            (bb.min_z()..=bb.max_z())
                .flat_map(|z| (bb.min_x()..=bb.max_x()).map(move |x| (x, z)))
                .map(|(x, z)| level.height_at(HeightmapKind::MotionBlockingNoLeaves, x, z))
                .min()
        })
    }
}
