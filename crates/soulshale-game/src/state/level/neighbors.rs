use soulshale_base::{BlockPos, Direction};
use soulshale_data::block::{BlockId, BlockState};

/// One queued update (`CollectingNeighborUpdater.NeighborUpdates`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Update {
    /// `ShapeUpdate`.
    Shape {
        direction: Direction,
        neighbour_state: BlockState,
        pos: BlockPos,
        neighbour_pos: BlockPos,
        flags: u32,
        limit: i32,
    },
    /// `SimpleNeighborUpdate`.
    Simple { pos: BlockPos, source: BlockId },
    /// `FullNeighborUpdate`: the update of a given state.
    Full {
        state: BlockState,
        pos: BlockPos,
        source: BlockId,
        moved: bool,
    },
    /// `MultiNeighborUpdate`: the neighbours of `source_pos` except `skip`, one per step.
    Multi {
        source_pos: BlockPos,
        source: BlockId,
        skip: Option<Direction>,
        index: usize,
    },
}

/// The updater state of a level.
#[derive(Debug)]
pub struct NeighborUpdater {
    pub(crate) max_chained: i32,
    pub(crate) stack: Vec<Update>,
    pub(crate) added_this_layer: Vec<Update>,
    pub(crate) count: i32,
    pub(crate) faces: FaceReads,
    /// The batch of physics events in the making, kept for its memory.
    pub(crate) batch: Vec<crate::event::PhysicsEntry>,
    /// The level's hooks at hand for those batches: taken out while one runs, so that none
    /// counts a reference to them.
    pub(crate) batch_hooks: crate::state::entities::EntityHooks,
    /// The physics event of a changed block itself, which comes right after those of its
    /// neighbours: the batch of the last ones takes it along.
    pub(crate) own: Option<crate::event::PhysicsEntry>,
    /// Whether that event passed, once a batch fired it.
    pub(crate) own_passed: Option<bool>,
    /// The running batch ends with that event: the stack holds only updates that end with the
    /// batch's other events ([`crate::state::Level::end_batched_updates`]).
    pub(crate) own_last: bool,
}

/// The blocks a multi-neighbour update read around its source (`center`) while reads were
/// pure ([`soulshale_world::chunks::Chunks::reads_are_pure`]), under the chunks' read key
/// `key`: the shape updates of the same block change read the same neighbours, and while the
/// key and pure reads last, those reads give these states and have no side effects.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FaceReads {
    pub(crate) key: (u64, u64),
    pub(crate) center: BlockPos,
    /// One bit per [`Direction`] whose state is known.
    pub(crate) known: u8,
    /// By [`Direction`].
    pub(crate) states: [BlockState; 6],
}

impl FaceReads {
    pub(crate) const NONE: FaceReads = FaceReads {
        key: (0, 0),
        center: BlockPos::new(0, 0, 0),
        known: 0,
        states: [BlockState::AIR; 6],
    };
}
