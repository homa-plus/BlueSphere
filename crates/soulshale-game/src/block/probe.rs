//! Asking block behaviour ahead of a plugin event without changing the level.

use soulshale_base::BlockPos;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_block::BlockLevel;
use soulshale_data::block::{BlockId, BlockState};

use crate::state::level::Level;

/// A level that block behaviour only asks: what it schedules is dropped, its draws come from a
/// copy of the level random, and plugins hear nothing.
pub(crate) struct Probe<'a> {
    level: &'a Level,
    random: LegacyRandom,
}

impl<'a> Probe<'a> {
    pub(crate) fn new(level: &'a Level) -> Probe<'a> {
        Probe {
            level,
            random: level.random_ref().clone(),
        }
    }
}

impl BlockLevel for Probe<'_> {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.level.block(pos)
    }

    fn moving_piston_boxes(&self, pos: BlockPos, out: &mut Vec<[f64; 6]>) {
        BlockLevel::moving_piston_boxes(self.level, pos, out);
    }

    fn min_y(&self) -> i32 {
        BlockLevel::min_y(self.level)
    }

    fn raw_brightness(&self, pos: BlockPos) -> i32 {
        BlockLevel::raw_brightness(self.level, pos)
    }

    fn random_int(&mut self, bound: i32) -> i32 {
        self.random.next_int_bounded(bound)
    }

    fn schedule_block_tick(&mut self, _: BlockPos, _: BlockId, _: i32) {}

    fn schedule_fluid_tick(&mut self, _: BlockPos, _: u16) {}

    fn has_block_tick(&self, pos: BlockPos, block: BlockId) -> bool {
        BlockLevel::has_block_tick(self.level, pos, block)
    }

    fn comparator_output(&self, pos: BlockPos) -> i32 {
        BlockLevel::comparator_output(self.level, pos)
    }
}
