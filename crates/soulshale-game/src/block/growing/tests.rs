//! `GROWTH_BLOCKS` with bone meal that needs no features; trees and the like are in
//! `soulshale-test`'s `growth_blocks`.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, Direction};
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::ids;
use soulshale_data::block::property::{DOUBLE_BLOCK_HALF, FLOWER_AMOUNT};
use soulshale_data::block::values::DoubleBlockHalf;
use soulshale_data::item::ids as items;

use super::GrowthCause;
use crate::block::bonemeal::{Fertilized, fertilize};
use crate::block::container;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentLevel};
use crate::item::ItemStack;
use crate::level::tests::flat_level;
use crate::level::{Level, update};

/// Rooted dirt over air, where hanging roots grow, next to water.
const DIRT: BlockPos = BlockPos::new(4, -58, 4);

type Handler = fn(&mut Level, &mut Event);

struct Listener {
    handler: Handler,
    seen: Mutex<Vec<Event>>,
}

impl GameHooks for Listener {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::GrowthBlocks
    }

    fn event(&self, _: HookWorld<'_>, _: &mut Event) {
        panic!("GROWTH_BLOCKS lends the level");
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        self.seen.lock().expect("one thread").push(event.clone());
        (self.handler)(lent.level, event);
    }
}

fn listen(level: &mut Level, handler: Handler) -> Arc<Listener> {
    let listener = Arc::new(Listener {
        handler,
        seen: Mutex::default(),
    });
    level.set_hooks(listener.clone());
    listener
}

fn rooted_dirt() -> Level {
    let mut level = flat_level();
    level.set_block(DIRT, ids::ROOTED_DIRT.default_state(), update::ALL);
    let water = DIRT.relative(Direction::North);
    level.set_block(water, ids::WATER.default_state(), update::ALL);
    level
}

/// Uses one of two bone meal at the side of the block at `pos`; how many are left.
fn bone_meal(level: &mut Level, pos: BlockPos, by: GrowthCause) -> (Fertilized, i32) {
    let mut stack = ItemStack::new(items::BONE_MEAL.0, 2);
    let used = fertilize(level, pos, Some(Direction::North), &mut stack, by);
    (used, stack.count)
}

#[test]
fn nothing_is_planned_while_nobody_listens() {
    struct Deaf;
    impl GameHooks for Deaf {
        fn wants(&self, kind: EventKind) -> bool {
            kind == EventKind::BlockFertilize
        }
    }
    let plans = || super::PLANS.get();
    let before = plans();
    for hooks in [false, true] {
        let mut level = rooted_dirt();
        if hooks {
            level.set_hooks(Arc::new(Deaf));
        }
        bone_meal(&mut level, DIRT, GrowthCause::Plugin);
        assert!(level.block(DIRT.below()).is(ids::HANGING_ROOTS));
    }
    assert_eq!(plans(), before);
    let mut level = rooted_dirt();
    listen(&mut level, |_, _| {});
    bone_meal(&mut level, DIRT, GrowthCause::Plugin);
    assert_eq!(plans(), before + 1);
}

/// Cancelled, nothing grows, also not in the water at the clicked side, and the bone meal stays;
/// with every block taken out it is used up.
#[test]
fn a_refused_growth_changes_nothing() {
    let by = GrowthCause::Player(7);
    let mut level = rooted_dirt();
    let listener = listen(&mut level, |_, event| event.cancelled = true);
    let used = bone_meal(&mut level, DIRT, by);
    assert_eq!(used, (Fertilized::Cancelled(DIRT), 2));
    assert!(level.block(DIRT.below()).is_air());
    let water = DIRT.relative(Direction::North);
    assert!(level.block(water).is(ids::WATER));
    let seen = listener.seen.lock().expect("one thread");
    assert_eq!(seen.len(), 1);
    assert_eq!((seen[0].pos, seen[0].player, seen[0].cause), (DIRT, 7, 1));
    assert_eq!(seen[0].key, "");
    assert_eq!(seen[0].blocks.len(), 1);
    assert_eq!(seen[0].blocks[0].pos, DIRT.below());

    let mut level = rooted_dirt();
    listen(&mut level, |_, event| event.blocks[0].keep = false);
    assert_eq!(bone_meal(&mut level, DIRT, by), (Fertilized::At(DIRT), 1));
    assert!(level.block(DIRT.below()).is_air());
}

#[test]
fn a_handler_may_change_a_state() {
    let mut level = rooted_dirt();
    listen(&mut level, |_, event| {
        event.blocks[0].set_state(u32::from(ids::GLASS.default_state().0));
        event.blocks[0].set_state(u32::from(u16::MAX));
        event.blocks[0].set_state(u32::MAX);
    });
    bone_meal(&mut level, DIRT, GrowthCause::Dispenser);
    assert!(level.block(DIRT.below()).is(ids::GLASS));
}

/// A container that stands at a planned place by the time the blocks are placed stays, with
/// what is in it.
#[test]
fn a_block_that_came_in_between_stays() {
    let mut level = rooted_dirt();
    listen(&mut level, |level, event| {
        let pos = event.blocks[0].pos;
        level.set_block(pos, ids::CHEST.default_state(), update::ALL);
        let slots = container::items_mut(level, pos).expect("a chest");
        slots[0] = ItemStack::new(items::DIAMOND.0, 5);
    });
    bone_meal(&mut level, DIRT, GrowthCause::Plugin);
    assert!(level.block(DIRT.below()).is(ids::CHEST));
    let slots = container::items(&level, DIRT.below()).expect("a chest");
    assert_eq!(slots[0].count, 5);
    assert_eq!(level.entities.all_items().count(), 0);
}

/// Flowers that only drop an item drop one, with and without a listener, and fire no event.
#[test]
fn a_flower_drops_one_item() {
    let lower = ids::SUNFLOWER.default_state();
    let upper = lower.set(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper);
    let petals = ids::PINK_PETALS.default_state().set(FLOWER_AMOUNT, 4);
    let flags = update::CLIENTS | update::KNOWN_SHAPE;
    for listens in [false, true] {
        for flower in [lower, petals] {
            let mut level = flat_level();
            let pos = BlockPos::new(4, -60, 4);
            level.set_block(pos, flower, flags);
            if flower == lower {
                level.set_block(pos.above(), upper, flags);
            }
            if listens {
                listen(&mut level, |_, event| panic!("{event:?}"));
            }
            let used = bone_meal(&mut level, pos, GrowthCause::Plugin);
            assert_eq!(used, (Fertilized::At(pos), 1));
            let dropped: Vec<_> = level.entities.all_items().collect();
            assert_eq!(dropped.len(), 1);
        }
    }
}
