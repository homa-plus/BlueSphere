//! Growth that plugins see before it happens (`GROWTH_BLOCKS`): trees, huge plants and bone meal.
//!
//! The rules of growing run on [`Grow`]: on the level itself while no plugin listens, else on a
//! [`Plan`], which keeps what they would write. Plugins may take single blocks out of the plan or
//! change their states ([`ask`]), then the level gets the rest in the same order and with the
//! same flags. As on Paper every block stands alone: nothing is taken out or added because its
//! neighbour was, and what cannot stay breaks by the normal rules.

use soulshale_base::hash::FxHashMap;
use soulshale_base::random::{DecorationRandom, LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_block::{BlockLevel, StateExt};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_nbt::Tag;
use soulshale_worldgen::feature::FeatureContext;
use soulshale_worldgen::feature::region::LiveLevel;
use soulshale_worldgen::proto::ProtoChunk;

use super::hook_events as he;
use super::tree::{self, TreeFeatures};
use crate::hooks::{Event, EventKind, LentLevel, Place, PlannedBlock, codes::grow_cause};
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

    /// [`Self::set_block`] of a block that grows unless a plugin cancels it.
    fn grow(&mut self, pos: BlockPos, new: BlockState, flags: u32) -> bool {
        self.may_grow(pos, new) && self.set_block(pos, new, flags)
    }

    /// Whether plugins let the block at `source` spread to `pos`, which becomes `new`
    /// (`BLOCK_SPREAD`).
    fn may_spread(&mut self, source: BlockPos, pos: BlockPos, new: BlockState) -> bool;

    /// [`Self::set_block`] of a block that spreads from `source` unless a plugin cancels it.
    fn spread(&mut self, source: BlockPos, pos: BlockPos, new: BlockState, flags: u32) -> bool {
        self.may_spread(source, pos, new) && self.set_block(pos, new, flags)
    }

    /// The tree, huge mushroom or huge fungus `feature` is about to grow.
    fn grows(&mut self, _feature: &'static str) {}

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

    fn may_spread(&mut self, source: BlockPos, pos: BlockPos, new: BlockState) -> bool {
        he::may_spread(self, source, pos, new)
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
    Bees(BlockPos, Vec<Tag>),
    Neighbours(BlockPos, BlockId),
}

/// Copies of the chunks around one feature, which the next feature there uses again.
struct Area {
    center: ChunkPos,
    chunks: Vec<ProtoChunk>,
    /// How many steps of the plan they follow.
    mirrored: usize,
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
    areas: Vec<Area>,
    /// What [`Grow::grows`] named; empty for none.
    feature: &'static str,
}

impl<'l> Plan<'l> {
    pub(super) fn new(level: &'l Level, random: LegacyRandom) -> Self {
        #[cfg(test)]
        PLANS.set(PLANS.get() + 1);
        Self {
            level,
            random,
            steps: Vec::new(),
            now: FxHashMap::default(),
            order: Vec::new(),
            areas: Vec::new(),
            feature: "",
        }
    }

    /// Each written block once, in the order first written, with its last state; and the random.
    pub(super) fn into_blocks(self) -> (Vec<(BlockPos, BlockState)>, LegacyRandom) {
        let blocks = self.order.iter().map(|&p| (p, self.now[&p])).collect();
        (blocks, self.random)
    }

    /// Whether plugins let the block at `source` change the one at `pos` to `new` (`kind`).
    fn may_change(
        &self,
        kind: EventKind,
        source: BlockPos,
        pos: BlockPos,
        new: BlockState,
    ) -> bool {
        he::passes(self.level, kind, |base| Event {
            pos,
            from: Place::at(crate::game_events::center(source)),
            key: he::state_text(self.block(pos)),
            state: Some(new),
            ..base
        })
    }

    /// The blocks written since the step `from`, in order.
    fn writes_from(&self, from: usize) -> impl Iterator<Item = (BlockPos, BlockState)> + '_ {
        self.steps[from..].iter().filter_map(|step| match step {
            Step::Block(pos, state, _) => Some((*pos, *state)),
            _ => None,
        })
    }

    /// The copies around the chunk `center`, with every block written so far; `None` when a
    /// chunk is not loaded.
    fn take_area(&mut self, center: ChunkPos) -> Option<Area> {
        let mut area = if let Some(i) = self.areas.iter().position(|a| a.center == center) {
            self.areas.swap_remove(i)
        } else {
            Area {
                center,
                chunks: tree::copy_area(self.level, center)?,
                mirrored: 0,
            }
        };
        for (pos, state) in self.writes_from(area.mirrored) {
            if let Some(chunk) = area.chunks.iter_mut().find(|c| c.pos() == pos.chunk()) {
                chunk.set_block(pos.x, pos.y, pos.z, state);
            }
        }
        area.mirrored = self.steps.len();
        Some(area)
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
        if !self.level.in_height(pos.y) {
            return false;
        }
        // Setting the state a block has does nothing, but plugins see it: a tree without room
        // is its sapling, put back.
        let changes = self.block(pos) != state;
        if self.now.insert(pos, state).is_none() {
            self.order.push(pos);
        }
        self.steps.push(Step::Block(pos, state, flags));
        changes
    }

    fn pop_resource(&mut self, pos: BlockPos, stack: ItemStack) {
        self.steps.push(Step::Drop(pos, stack));
    }

    fn grows(&mut self, feature: &'static str) {
        self.feature = feature;
    }

    fn may_grow(&mut self, pos: BlockPos, new: BlockState) -> bool {
        self.may_change(EventKind::BlockGrow, pos, pos, new)
    }

    fn may_spread(&mut self, source: BlockPos, pos: BlockPos, new: BlockState) -> bool {
        self.may_change(EventKind::BlockSpread, source, pos, new)
    }

    fn place_with(
        &mut self,
        trees: &TreeFeatures,
        origin: BlockPos,
        f: impl FnOnce(&mut FeatureContext<'_, '_>) -> bool,
    ) -> bool {
        let Some(mut area) = self.take_area(origin.chunk()) else {
            return false;
        };
        let random = std::mem::replace(&mut self.random, LegacyRandom::new(0));
        let mut random = DecorationRandom::legacy(random);
        let live = Planned {
            plan: self,
            mirrored: &mut area.mirrored,
        };
        let placed = tree::run_live(trees, &mut area.chunks, Box::new(live), &mut random, f);
        self.random = random.into_legacy().unwrap_or_else(|| LegacyRandom::new(0));
        self.areas.push(area);
        placed
    }
}

/// A plan as the live world of a feature.
struct Planned<'p, 'l> {
    plan: &'p mut Plan<'l>,
    /// How many steps the region's copies follow ([`Area::mirrored`]).
    mirrored: &'p mut usize,
}

impl LiveLevel for Planned<'_, '_> {
    fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: i32) -> bool {
        Grow::set_block(self.plan, pos, state, flags.cast_unsigned())
    }

    fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: i32) {
        BlockLevel::schedule_block_tick(self.plan, pos, block, delay);
    }

    fn schedule_fluid_tick(&mut self, pos: BlockPos, fluid: u16, delay: i32) {
        self.plan.steps.push(Step::FluidTick(pos, fluid, delay));
    }

    fn block(&self, pos: BlockPos) -> BlockState {
        BlockLevel::block(self.plan, pos)
    }

    fn store_bees(&mut self, pos: BlockPos, bees: &[Tag]) {
        self.plan.steps.push(Step::Bees(pos, bees.to_vec()));
    }

    fn update_neighbours(&mut self, pos: BlockPos, block: BlockId) {
        self.plan.steps.push(Step::Neighbours(pos, block));
    }

    fn take_changes(&mut self, out: &mut Vec<(BlockPos, BlockState)>) {
        out.extend(self.plan.writes_from(*self.mirrored));
        *self.mirrored = self.plan.steps.len();
    }
}

/// What makes something grow (`cause` of `GROWTH_BLOCKS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrowthCause {
    /// It grows on its own.
    RandomTick,
    /// Bone meal of the player with this UUID.
    Player(u128),
    /// Bone meal in a dispenser.
    Dispenser,
    /// Bone meal of a plugin.
    Plugin,
}

impl GrowthCause {
    /// The player that used the bone meal (0 for none).
    pub(super) fn player(self) -> u128 {
        match self {
            GrowthCause::Player(uuid) => uuid,
            _ => 0,
        }
    }

    fn code(self) -> u32 {
        match self {
            GrowthCause::RandomTick => grow_cause::RANDOM_TICK,
            GrowthCause::Player(_) => grow_cause::PLAYER,
            GrowthCause::Dispenser => grow_cause::DISPENSER,
            GrowthCause::Plugin => grow_cause::PLUGIN,
        }
    }
}

/// What grows, for `GROWTH_BLOCKS`.
pub(super) struct What {
    /// The sapling or plant, or the block the bone meal was used on.
    pub pos: BlockPos,
    pub state: BlockState,
    pub by: GrowthCause,
}

/// Whether a plugin wants to see growth before it happens; else the rules run on the level.
#[inline]
pub(super) fn watched(level: &Level) -> bool {
    level.wants_hook(EventKind::GrowthBlocks)
}

/// What becomes of a planned block that is not placed as planned.
#[derive(Clone, Copy)]
enum Fate {
    /// The block there stays.
    Stays,
    /// This state is placed instead, by the step with this index.
    Becomes(BlockState, usize),
}

/// Plans the growth `grow`, lets plugins take blocks out of it or change their states
/// (`GROWTH_BLOCKS`) and carries out the rest. What `grow` answers; `None` when a plugin
/// cancelled: then nothing changes.
#[cold]
pub(super) fn ask<R>(
    level: &mut Level,
    what: &What,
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
        feature,
        ..
    } = plan;
    *level.random() = random;
    let before: Vec<BlockState> = order.iter().map(|&p| level.block(p)).collect();
    let planned: Vec<PlannedBlock> = order
        .iter()
        .map(|&pos| PlannedBlock::new(pos, now[&pos]))
        .collect();
    let mut fates = FxHashMap::default();
    if !planned.is_empty()
        && let Some(hooks) = level.hooks_for(EventKind::GrowthBlocks)
    {
        let mut event = Event {
            pos: what.pos,
            state: Some(what.state),
            player: what.by.player(),
            cause: what.by.code(),
            key: feature.to_owned(),
            blocks: planned.clone(),
            ..Event::new(EventKind::GrowthBlocks)
        };
        hooks.event_level(&mut LentLevel::of(level), &mut event);
        if event.cancelled {
            return None;
        }
        for (planned, block) in planned.iter().zip(&event.blocks) {
            if !block.keep {
                fates.insert(planned.pos, Fate::Stays);
            } else if block.state != planned.state {
                fates.insert(planned.pos, Fate::Becomes(block.state, usize::MAX));
            }
        }
    }
    // What the plan did not see (a container that came in between) stays, and so does a block
    // that gets the state it has.
    for (&pos, &old) in order.iter().zip(&before) {
        let same = matches!(fates.get(&pos), Some(Fate::Becomes(state, _)) if *state == old);
        if same || level.block(pos) != old {
            fates.insert(pos, Fate::Stays);
        }
    }
    carry_out(level, steps, fates);
    Some(grown)
}

/// Does the steps of a plan to the level, except for what `fates` says about single blocks.
fn carry_out(level: &mut Level, steps: Vec<Step>, mut fates: FxHashMap<BlockPos, Fate>) {
    // A changed block is placed once, by its last step.
    for (i, step) in steps.iter().enumerate() {
        if let Step::Block(pos, ..) = step
            && let Some(Fate::Becomes(_, by)) = fates.get_mut(pos)
        {
            *by = i;
        }
    }
    for (i, step) in steps.into_iter().enumerate() {
        match step {
            Step::Block(pos, state, flags) => match fates.get(&pos) {
                None => {
                    level.set_block(pos, state, flags);
                }
                Some(&Fate::Becomes(state, by)) if by == i => {
                    level.set_block(pos, state, flags);
                }
                Some(_) => {}
            },
            Step::BlockTick(pos, block, delay) if !fates.contains_key(&pos) => {
                level.schedule_block_tick(pos, block, delay);
            }
            Step::FluidTick(pos, fluid, delay) if !fates.contains_key(&pos) => {
                level.schedule_fluid_tick(pos, fluid, delay);
            }
            Step::BlockTick(..) | Step::FluidTick(..) => {}
            Step::Neighbours(pos, block) => level.update_neighbors_at(pos, block),
            Step::Drop(pos, stack) => super::drops::pop_resource(level, pos, stack),
            Step::Bees(pos, bees) => {
                let placed = !matches!(fates.get(&pos), Some(Fate::Stays));
                if placed && level.block(pos).is(ids::BEE_NEST) {
                    super::beehive::store_bees(level, pos, &bees);
                }
            }
        }
    }
}

#[cfg(test)]
std::thread_local! {
    /// How many plans this thread made.
    static PLANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests;
