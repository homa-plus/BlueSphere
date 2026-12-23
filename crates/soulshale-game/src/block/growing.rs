//! Growth that plugins see before it happens (`GROWTH_BLOCKS`): trees, huge plants and bone meal.
//!
//! The rules of growing run on [`Grow`]: on the level itself while no plugin listens, else on a
//! [`Plan`], which keeps what they would write. Plugins may take single blocks out of the plan
//! ([`ask`]), then the level gets the rest in the same order and with the same flags.

use soulshale_base::BlockPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::random::{DecorationRandom, LegacyRandom, RandomSource};
use soulshale_block::{BlockLevel, PosExt, StateExt, UPDATE_SHAPE_ORDER};
use soulshale_data::block::property::DOUBLE_BLOCK_HALF;
use soulshale_data::block::values::DoubleBlockHalf;
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_worldgen::feature::FeatureContext;
use soulshale_worldgen::feature::region::LiveLevel;

use super::hook_events as he;
use super::tree::{self, TreeFeatures};
use crate::hooks::{Event, EventKind};
use crate::item::ItemStack;
use crate::state::Level;
use crate::update;

/// The world growing plants read and write: the level, or a [`Plan`] on top of it.
pub(super) trait Grow: BlockLevel + Sized {
    /// The level; under a plan as it was before the growth.
    fn base(&self) -> &Level;

    /// The level random.
    fn random(&mut self) -> &mut LegacyRandom;

    /// `setBlock(pos, state, flags)`.
    fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool;

    /// `Block.popResource`.
    fn pop_resource(&mut self, pos: BlockPos, stack: ItemStack);

    /// Whether plugins let the block at `pos` become `new` (`BLOCK_GROW`).
    fn may_grow(&mut self, pos: BlockPos, new: BlockState) -> bool;

    /// Runs `f` on a feature context around `origin` with the level random.
    fn place_with(
        &mut self,
        trees: &TreeFeatures,
        origin: BlockPos,
        f: impl FnOnce(&mut FeatureContext<'_, '_>) -> bool,
    ) -> bool;

    /// `setBlockAndUpdate(pos, state)`.
    fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) -> bool {
        self.set_block(pos, state, update::ALL)
    }

    /// `state.canSurvive(level, pos)`.
    fn can_survive(&self, state: BlockState, pos: BlockPos) -> bool {
        soulshale_block::can_survive(self, state, pos)
    }

    /// `isInsideBuildHeight(pos)`.
    fn in_height(&self, pos: BlockPos) -> bool {
        self.base().in_height(pos.y)
    }
}

impl Grow for Level {
    fn base(&self) -> &Level {
        self
    }

    fn random(&mut self) -> &mut LegacyRandom {
        Level::random(self)
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        Level::set_block(self, pos, state, flags)
    }

    fn pop_resource(&mut self, pos: BlockPos, stack: ItemStack) {
        super::drops::pop_resource(self, pos, stack);
    }

    fn may_grow(&mut self, pos: BlockPos, new: BlockState) -> bool {
        he::allows(self, EventKind::BlockGrow, pos, new)
    }

    fn place_with(
        &mut self,
        trees: &TreeFeatures,
        origin: BlockPos,
        f: impl FnOnce(&mut FeatureContext<'_, '_>) -> bool,
    ) -> bool {
        tree::place_live(self, trees, origin, f)
    }
}

/// One change of a plan, in the order the growth made it.
enum Step {
    Block(BlockPos, BlockState, u32),
    BlockTick(BlockPos, BlockId, i32),
    FluidTick(BlockPos, u16, i32),
    Drop(BlockPos, ItemStack),
}

/// What a growth would do to the level: reads see its own writes, the level stays as it is.
pub(super) struct Plan<'l> {
    level: &'l Level,
    random: LegacyRandom,
    steps: Vec<Step>,
    /// The state of each written block now.
    now: FxHashMap<BlockPos, BlockState>,
    /// Each written block once, in the order first written.
    order: Vec<BlockPos>,
    /// Writes a feature's region has not mirrored yet.
    fresh: Vec<(BlockPos, BlockState)>,
}

impl<'l> Plan<'l> {
    pub(super) fn new(level: &'l Level, random: LegacyRandom) -> Self {
        Self {
            level,
            random,
            steps: Vec::new(),
            now: FxHashMap::default(),
            order: Vec::new(),
            fresh: Vec::new(),
        }
    }

    /// Each written block once, in the order first written, with its last state; and the random.
    pub(super) fn into_blocks(self) -> (Vec<(BlockPos, BlockState)>, LegacyRandom) {
        let blocks = self.order.iter().map(|&p| (p, self.now[&p])).collect();
        (blocks, self.random)
    }
}

impl BlockLevel for Plan<'_> {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.now
            .get(&pos)
            .copied()
            .unwrap_or_else(|| self.level.block(pos))
    }

    fn min_y(&self) -> i32 {
        self.level.min_y()
    }

    fn raw_brightness(&self, pos: BlockPos) -> i32 {
        self.level.raw_brightness(pos)
    }

    fn random_int(&mut self, bound: i32) -> i32 {
        self.random.next_int_bounded(bound)
    }

    fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: i32) {
        self.steps.push(Step::BlockTick(pos, block, delay));
    }

    fn schedule_fluid_tick(&mut self, pos: BlockPos, fluid: u16) {
        let delay = super::fluid::tick_delay(self.level, fluid);
        self.steps.push(Step::FluidTick(pos, fluid, delay));
    }

    fn has_block_tick(&self, pos: BlockPos, block: BlockId) -> bool {
        BlockLevel::has_block_tick(self.level, pos, block)
    }
}

impl Grow for Plan<'_> {
    fn base(&self) -> &Level {
        self.level
    }

    fn random(&mut self) -> &mut LegacyRandom {
        &mut self.random
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        if !self.level.in_height(pos.y) || self.block(pos) == state {
            return false;
        }
        if self.now.insert(pos, state).is_none() {
            self.order.push(pos);
        }
        self.steps.push(Step::Block(pos, state, flags));
        self.fresh.push((pos, state));
        true
    }

    fn pop_resource(&mut self, pos: BlockPos, stack: ItemStack) {
        self.steps.push(Step::Drop(pos, stack));
    }

    fn may_grow(&mut self, pos: BlockPos, new: BlockState) -> bool {
        he::passes(self.level, EventKind::BlockGrow, |base| Event {
            pos,
            key: he::state_text(self.block(pos)),
            state: Some(new),
            ..base
        })
    }

    fn place_with(
        &mut self,
        trees: &TreeFeatures,
        origin: BlockPos,
        f: impl FnOnce(&mut FeatureContext<'_, '_>) -> bool,
    ) -> bool {
        let Some(mut copies) = tree::copy_area(self.level, origin) else {
            return false;
        };
        for (&pos, &state) in &self.now {
            if let Some(chunk) = copies.iter_mut().find(|c| c.pos() == pos.chunk()) {
                chunk.set_block(pos.x, pos.y, pos.z, state);
            }
        }
        self.fresh.clear();
        let random = std::mem::replace(&mut self.random, LegacyRandom::new(0));
        let mut random = DecorationRandom::legacy(random);
        let placed = tree::run_live(trees, &mut copies, Box::new(Planned(self)), &mut random, f);
        self.random = random.into_legacy().unwrap_or_else(|| LegacyRandom::new(0));
        placed
    }
}

/// A plan as the live world of a feature.
struct Planned<'p, 'l>(&'p mut Plan<'l>);

impl LiveLevel for Planned<'_, '_> {
    fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: i32) -> bool {
        Grow::set_block(self.0, pos, state, flags.cast_unsigned())
    }

    fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: i32) {
        BlockLevel::schedule_block_tick(self.0, pos, block, delay);
    }

    fn schedule_fluid_tick(&mut self, pos: BlockPos, fluid: u16, delay: i32) {
        self.0.steps.push(Step::FluidTick(pos, fluid, delay));
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        BlockLevel::block(self.0, pos)
    }

    fn take_changes(&mut self, out: &mut Vec<(BlockPos, BlockState)>) {
        out.append(&mut self.0.fresh);
    }
}

/// What grows, for `GROWTH_BLOCKS`.
pub(super) struct Cause {
    /// The sapling, plant or block that grows.
    pub pos: BlockPos,
    pub state: BlockState,
    /// The player that used bone meal (0 for none).
    pub player: u128,
    pub bone_meal: bool,
}

/// Whether a plugin wants to see growth before it happens; else the rules run on the level.
#[inline]
pub(super) fn watched(level: &Level) -> bool {
    level.wants_hook(EventKind::GrowthBlocks)
}

/// Plans the growth `grow`, lets plugins take blocks out of it (`GROWTH_BLOCKS`) and carries out
/// the rest. What `grow` answers; `None` when a plugin cancelled: then nothing changes.
#[cold]
pub(super) fn ask<R>(
    level: &mut Level,
    cause: &Cause,
    grow: impl FnOnce(&mut Plan<'_>) -> R,
) -> Option<R> {
    let random = std::mem::replace(level.random(), LegacyRandom::new(0));
    let mut plan = Plan::new(level, random);
    let grown = grow(&mut plan);
    let Plan {
        random,
        steps,
        now,
        order,
        ..
    } = plan;
    *level.random() = random;
    let blocks: Vec<(BlockPos, BlockState)> = order
        .iter()
        .map(|p| (*p, now[p]))
        .filter(|&(p, state)| level.block(p) != state)
        .collect();
    let mut out = FxHashSet::default();
    if !blocks.is_empty() {
        let event = he::fire(level, EventKind::GrowthBlocks, |base| Event {
            pos: cause.pos,
            state: Some(cause.state),
            player: cause.player,
            flags: u32::from(cause.bone_meal),
            text: super::portal::blocks_text(&blocks),
            ..base
        });
        if let Some(event) = event {
            if event.cancelled {
                return None;
            }
            if let Some(kept) = &event.text_out {
                let kept: FxHashSet<BlockPos> =
                    crate::hooks::parse_positions(kept.as_str()).collect();
                out.extend(blocks.iter().map(|b| b.0).filter(|p| !kept.contains(p)));
                take_out_dependents(level, &blocks, now, &mut out);
            }
        }
    }
    carry_out(level, steps, &out);
    if !out.is_empty() {
        update_edges(level, &blocks, &out);
    }
    Some(grown)
}

/// Adds the blocks to `out` that cannot be without one in it: the other half of a double plant,
/// what would lose its support (vines, cocoa, propagules, the rest of a column), and all of a
/// growing bamboo, whose leaves below change with its new top.
fn take_out_dependents(
    level: &Level,
    blocks: &[(BlockPos, BlockState)],
    now: FxHashMap<BlockPos, BlockState>,
    out: &mut FxHashSet<BlockPos>,
) {
    let view = |now| Plan {
        now,
        ..Plan::new(level, LegacyRandom::new(0))
    };
    let whole = view(now.clone());
    let mut rest = view(now);
    rest.now.retain(|p, _| !out.contains(p));
    loop {
        let before = out.len();
        let bamboo = blocks
            .iter()
            .any(|(p, state)| state.is(ids::BAMBOO) && out.contains(p));
        for &(pos, state) in blocks {
            if out.contains(&pos) {
                continue;
            }
            let half = match state.get(DOUBLE_BLOCK_HALF) {
                Some(DoubleBlockHalf::Lower) => Some(pos.above()),
                Some(DoubleBlockHalf::Upper) => Some(pos.below()),
                None => None,
            };
            if bamboo && state.is(ids::BAMBOO)
                || half.is_some_and(|p| out.contains(&p))
                || !rest.can_survive(state, pos) && whole.can_survive(state, pos)
            {
                out.insert(pos);
                rest.now.remove(&pos);
            }
        }
        if out.len() == before {
            return;
        }
    }
}

/// Does the steps of a plan to the level, except for the blocks in `out`.
fn carry_out(level: &mut Level, steps: Vec<Step>, out: &FxHashSet<BlockPos>) {
    for step in steps {
        match step {
            Step::Block(pos, state, flags) if !out.contains(&pos) => {
                level.set_block(pos, state, flags);
            }
            Step::BlockTick(pos, block, delay) if !out.contains(&pos) => {
                level.schedule_block_tick(pos, block, delay);
            }
            Step::FluidTick(pos, fluid, delay) if !out.contains(&pos) => {
                level.schedule_fluid_tick(pos, fluid, delay);
            }
            Step::Drop(pos, stack) => super::drops::pop_resource(level, pos, stack),
            _ => {}
        }
    }
}

/// Tells the blocks next to those in `out` what is there instead: they were planned with their
/// neighbours (the distance of leaves to a log, the faces of vines, the stem of a fruit).
fn update_edges(level: &mut Level, blocks: &[(BlockPos, BlockState)], out: &FxHashSet<BlockPos>) {
    for &(pos, _) in blocks.iter().filter(|b| !out.contains(&b.0)) {
        for direction in UPDATE_SHAPE_ORDER {
            let neighbour = pos.relative(direction);
            if out.contains(&neighbour) {
                let there = level.block(neighbour);
                level.neighbor_shape_changed(
                    direction,
                    pos,
                    neighbour,
                    there,
                    update::CLIENTS,
                    update::UPDATE_LIMIT - 1,
                );
            }
        }
    }
}
