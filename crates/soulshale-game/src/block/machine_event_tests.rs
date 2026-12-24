//! Plugin handlers of the furnace, brewing, campfire, crafter and hopper events, which get the level lent writable
//! ([`crate::hooks::GameHooks::event_level`]): they read the block and its slots, and the
//! block goes on with what they left there, so no item is lost or there twice.

use std::sync::Arc;

use soulshale_base::BlockPos;
use soulshale_data::block::ids as blocks;
use soulshale_data::item::ids as items;

use crate::block::container::items_mut;
use crate::hooks::{Event, EventKind, GameHooks, LentLevel};
use crate::item::ItemStack;
use crate::level::block_entity::BlockEntity;
use crate::level::{Level, update};

const POS: BlockPos = BlockPos::new(4, -60, 4);

/// A plugin that runs `.1` in every handler of the event `.0`.
struct On(EventKind, fn(&mut Level, &mut Event));

impl GameHooks for On {
    fn wants(&self, kind: EventKind) -> bool {
        kind == self.0
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        // The block and its slots are there to read.
        assert!(event.state.is_none_or(|s| s == lent.level.block(POS)));
        assert!(lent.level.block_entity(POS).is_some());
        (self.1)(lent.level, event);
        lent.level.note_plugin_write();
    }
}

fn put(level: &mut Level, slot: usize, stack: ItemStack) {
    items_mut(level, POS).expect("container")[slot] = stack;
}

fn slots(level: &Level) -> Vec<ItemStack> {
    crate::block::container::items(level, POS).map_or_else(Vec::new, <[ItemStack]>::to_vec)
}

fn water() -> ItemStack {
    let mut bottle = ItemStack::new(items::POTION.0, 1);
    let id = soulshale_data::registry::POTION
        .id("minecraft:water")
        .expect("water");
    bottle.patch_mut().set(
        soulshale_protocol::components::ids::POTION_CONTENTS,
        crate::recipe::potion_contents(id),
    );
    bottle
}

fn level(block: soulshale_data::block::BlockId, on: On) -> Level {
    let mut level = crate::level::tests::flat_level();
    level.set_game_data(Some(crate::menu::tests::install_data()));
    level.set_block(POS, block.default_state(), update::ALL);
    level.set_hooks(Arc::new(on));
    level
}

/// The slots of a stand with a water bottle in slot 0, a sword (no potion) in slot 1 and two
/// nether warts after its brew finished with the handler `on`.
fn brewed(on: fn(&mut Level, &mut Event)) -> Vec<ItemStack> {
    let mut level = level(blocks::BREWING_STAND, On(EventKind::Brew, on));
    put(&mut level, 0, water());
    put(&mut level, 1, ItemStack::new(items::IRON_SWORD.0, 1));
    put(&mut level, 3, ItemStack::new(items::NETHER_WART.0, 2));
    if let Some(BlockEntity::BrewingStand(b)) = level.block_entity_mut(POS) {
        b.brew_time = 1;
        b.ingredient = items::NETHER_WART.0;
    }
    level.tick_block_entities();
    slots(&level)
}

#[test]
fn a_brew_goes_on_with_what_its_handler_left() {
    let warts = |n| ItemStack::new(items::NETHER_WART.0, n);
    let sword = ItemStack::new(items::IRON_SWORD.0, 1);
    let gold = |n| ItemStack::new(items::GOLD_INGOT.0, n);

    let normal = brewed(|_, _| {});
    assert!(normal[0].item == items::POTION.0 && normal[0] != water());
    assert_eq!(normal[1..4], [sword.clone(), ItemStack::EMPTY, warts(1)]);

    let cancelled = brewed(|_, ev| ev.cancelled = true);
    assert_eq!(cancelled[0], water());
    assert_eq!(cancelled[3], warts(2));

    let changed = brewed(|_, ev| {
        ev.item_out = Some("[{id:\"minecraft:gold_ingot\",count:3},{},{}]".to_owned());
    });
    assert_eq!(changed[..2], [gold(3), ItemStack::EMPTY]);
    assert_eq!(changed[3], warts(1));

    // A bottle taken out does not come back brewed.
    let taken = brewed(|level, _| put(level, 0, ItemStack::EMPTY));
    assert_eq!(taken[..2], [ItemStack::EMPTY, sword]);
    assert_eq!(taken[3], warts(1));

    // Without the reagent nothing brews; what a handler put in stays.
    let taken = brewed(|level, _| put(level, 3, ItemStack::EMPTY));
    assert_eq!((&taken[0], &taken[3]), (&water(), &ItemStack::EMPTY));
    let filled = brewed(|level, _| put(level, 3, ItemStack::new(items::NETHER_WART.0, 9)));
    assert_eq!(filled[3], warts(8));

    // The stand is gone, with it its items.
    let removed = brewed(|level, _| {
        level.set_block(POS, blocks::AIR.default_state(), update::ALL);
    });
    assert_eq!(removed, []);
}

/// The slots of a furnace with two raw iron and two coal after the tick in which `kind` fires,
/// handled by `on`: it lights, or finishes an item.
fn smelted(kind: EventKind, on: fn(&mut Level, &mut Event)) -> Vec<ItemStack> {
    let mut level = level(blocks::FURNACE, On(kind, on));
    put(&mut level, 0, ItemStack::new(items::RAW_IRON.0, 2));
    put(&mut level, 1, ItemStack::new(items::COAL.0, 2));
    if let Some(BlockEntity::Furnace(f)) = level.block_entity_mut(POS) {
        f.cooking_total_time = 200;
        if kind == EventKind::FurnaceSmelt {
            (f.lit_time_remaining, f.lit_total_time, f.cooking_timer) = (100, 1600, 199);
        }
    }
    level.tick_block_entities();
    slots(&level)
}

#[test]
fn a_furnace_goes_on_with_what_its_handler_left() {
    let raw = |n| ItemStack::new(items::RAW_IRON.0, n);
    let coal = |n| ItemStack::new(items::COAL.0, n);
    let iron = |n| ItemStack::new(items::IRON_INGOT.0, n);
    let none = ItemStack::EMPTY;
    let (burn, start, smelt) = (
        EventKind::FurnaceBurn,
        EventKind::FurnaceStartSmelt,
        EventKind::FurnaceSmelt,
    );

    assert_eq!(smelted(burn, |_, _| {}), [raw(2), coal(1), none.clone()]);
    assert_eq!(
        smelted(burn, |_, ev| ev.cancelled = true),
        [raw(2), coal(2), none.clone()]
    );
    let out = smelted(burn, |level, _| put(level, 1, ItemStack::EMPTY));
    assert_eq!(out, [raw(2), none.clone(), none.clone()]);
    let out = smelted(burn, |level, _| {
        put(level, 1, ItemStack::new(items::COAL.0, 9));
    });
    assert_eq!(out, [raw(2), coal(8), none.clone()]);

    // The item that starts is taken out: the furnace burns, nothing else changes.
    let out = smelted(start, |level, _| put(level, 0, ItemStack::EMPTY));
    assert_eq!(out, [none.clone(), coal(1), none.clone()]);

    assert_eq!(smelted(smelt, |_, _| {}), [raw(1), coal(2), iron(1)]);
    assert_eq!(
        smelted(smelt, |_, ev| ev.cancelled = true),
        [raw(2), coal(2), none.clone()]
    );
    let out = smelted(smelt, |level, _| put(level, 0, ItemStack::EMPTY));
    assert_eq!(out, [none.clone(), coal(2), none.clone()]);
    // No room is left for the result.
    let out = smelted(smelt, |level, _| {
        put(level, 2, ItemStack::new(items::IRON_INGOT.0, 64));
    });
    assert_eq!(out, [raw(2), coal(2), iron(64)]);

    for kind in [burn, start, smelt] {
        let out = smelted(kind, |level, _| {
            level.set_block(POS, blocks::AIR.default_state(), update::ALL);
        });
        assert_eq!(out, []);
    }
}

/// The first slot of the chest a hopper with one stone feeds, and of the hopper, after the search
/// for the chest, handled by `on`.
fn searched(on: fn(&mut Level, &mut Event)) -> (Option<ItemStack>, Option<ItemStack>) {
    let mut level = level(blocks::HOPPER, On(EventKind::HopperSearch, on));
    level.set_block(BELOW, blocks::CHEST.default_state(), update::ALL);
    put(&mut level, 0, ItemStack::new(items::STONE.0, 1));
    level.tick_block_entities();
    let first = |pos| crate::block::container::items(&level, pos).map(|s| s[0].clone());
    (first(BELOW), first(POS))
}

const BELOW: BlockPos = BlockPos::new(4, -61, 4);

#[test]
fn a_hopper_goes_on_with_what_its_handler_left() {
    let none = Some(ItemStack::EMPTY);
    let stone = Some(ItemStack::new(items::STONE.0, 1));
    let gold = ItemStack::new(items::GOLD_INGOT.0, 3);
    assert_eq!(searched(|_, _| {}), (stone.clone(), none.clone()));

    // What a handler puts into the chest is there before the hopper's item.
    let filled = searched(|level, _| {
        items_mut(level, BELOW).expect("chest")[0] = ItemStack::new(items::GOLD_INGOT.0, 3);
    });
    assert_eq!(filled, (Some(gold), none.clone()));

    // The chest or the hopper is gone: no item moves.
    let removed = searched(|level, _| {
        level.set_block(BELOW, blocks::AIR.default_state(), update::ALL);
    });
    assert_eq!(removed, (None, stone.clone()));
    let removed = searched(|level, _| {
        level.set_block(POS, blocks::AIR.default_state(), update::ALL);
    });
    assert_eq!(removed, (none, None));
}

/// The slots of a crafter with a log and the planks of `on`'s craft on the ground.
fn crafted(on: fn(&mut Level, &mut Event)) -> (ItemStack, i32) {
    let mut level = level(blocks::CRAFTER, On(EventKind::CrafterCraft, on));
    put(&mut level, 0, ItemStack::new(items::OAK_LOG.0, 5));
    let state = level.block(POS);
    crate::block::crafter::tick(&mut level, state, POS);
    let ids: Vec<_> = level.entities.store.ids().collect();
    let planks = ids
        .into_iter()
        .filter_map(|id| level.entities.item(id))
        .filter(|i| i.stack.item == items::OAK_PLANKS.0)
        .map(|i| i.stack.count)
        .sum();
    let left = slots(&level).first().cloned().unwrap_or_default();
    (left, planks)
}

#[test]
fn a_crafter_goes_on_with_what_its_handler_left() {
    let logs = |n| ItemStack::new(items::OAK_LOG.0, n);
    assert_eq!(crafted(|_, _| {}), (logs(4), 4));
    assert_eq!(crafted(|_, ev| ev.cancelled = true), (logs(5), 0));
    // A plugin's recipe that uses up three logs.
    let more = crafted(|level, _| put(level, 0, ItemStack::new(items::OAK_LOG.0, 3)));
    assert_eq!(more, (logs(2), 4));
    let removed = crafted(|level, _| {
        level.set_block(POS, blocks::AIR.default_state(), update::ALL);
    });
    assert_eq!(removed, (ItemStack::EMPTY, 0));
}

#[test]
fn a_crafter_without_its_ingredients_does_not_craft() {
    let logs = |n| ItemStack::new(items::OAK_LOG.0, n);
    let stone = || ItemStack::new(items::STONE.0, 2);
    // Taken out, also with another result set: neither is made.
    let taken = crafted(|level, _| put(level, 0, ItemStack::EMPTY));
    assert_eq!(taken, (ItemStack::EMPTY, 0));
    let set = crafted(|level, ev| {
        put(level, 0, ItemStack::EMPTY);
        let planks = ItemStack::new(items::OAK_PLANKS.0, 9);
        ev.item_out = Some(crate::hooks::item_snbt(&planks));
    });
    assert_eq!(set, (ItemStack::EMPTY, 0));
    // Something else in their place stays whole.
    let swapped = crafted(|level, _| put(level, 0, ItemStack::new(items::STONE.0, 2)));
    assert_eq!(swapped, (stone(), 0));
    // One is enough, wherever it lies and whatever a handler put beside it.
    let part = crafted(|level, _| put(level, 0, ItemStack::new(items::OAK_LOG.0, 1)));
    assert_eq!(part, (ItemStack::EMPTY, 4));
    let moved = crafted(|level, _| {
        put(level, 0, ItemStack::EMPTY);
        put(level, 4, ItemStack::new(items::OAK_LOG.0, 5));
    });
    assert_eq!(moved, (ItemStack::EMPTY, 4));
    let added = crafted(|level, _| put(level, 4, ItemStack::new(items::STONE.0, 2)));
    assert_eq!(added, (logs(4), 4));
}

/// The first slot of a campfire whose food just finished, handled by `on`, and how many items
/// The logs left in a crafter with five, its planks in the chest in front (`chest`) and those on
/// the ground after a craft with the handler `on` of `kind`.
fn ejected(kind: EventKind, chest: bool, on: fn(&mut Level, &mut Event)) -> (i32, i32, i32) {
    let front = POS.relative(soulshale_base::Direction::North);
    let mut level = level(blocks::CRAFTER, On(kind, on));
    if chest {
        level.set_block(front, blocks::CHEST.default_state(), update::ALL);
    }
    put(&mut level, 0, ItemStack::new(items::OAK_LOG.0, 5));
    let state = level.block(POS);
    crate::block::crafter::tick(&mut level, state, POS);
    let ground: Vec<_> = level.entities.store.ids().collect();
    let ground = ground.into_iter().filter_map(|id| level.entities.item(id));
    let ground = ground.map(|i| i.stack.count).sum();
    let count = |pos| {
        let items = crate::block::container::items(&level, pos).unwrap_or_default();
        items.iter().map(|s| s.count).sum()
    };
    (count(POS), count(front), ground)
}

#[test]
fn a_crafter_asks_before_its_result_goes_into_a_container() {
    use EventKind::InventoryMoveItem as Move;
    let whole = ejected(Move, true, |_, ev| {
        assert_eq!(ev.value, 1, "the crafter pushes");
        let planks = ItemStack::new(items::OAK_PLANKS.0, 4);
        assert_eq!(ev.item, crate::hooks::item_snbt(&planks));
    });
    assert_eq!(whole, (4, 4, 0));
    // Cancelled it drops, as on Paper; another stack or none takes its place.
    assert_eq!(ejected(Move, true, |_, ev| ev.cancelled = true), (4, 0, 4));
    let changed = ejected(Move, true, |_, ev| {
        ev.item_out = Some(crate::hooks::item_snbt(&ItemStack::new(items::STONE.0, 2)));
    });
    assert_eq!(changed, (4, 2, 0));
    let emptied = ejected(Move, true, |_, ev| ev.item_out = Some("{}".to_owned()));
    assert_eq!(emptied, (4, 0, 0));
    // Without the container the result drops.
    let gone = ejected(Move, true, |level, _| {
        let front = POS.relative(soulshale_base::Direction::North);
        level.set_block(front, blocks::AIR.default_state(), update::ALL);
    });
    assert_eq!(gone, (4, 0, 4));
}

#[test]
fn a_composter_takes_one_item_of_what_a_crafter_ejects() {
    use soulshale_block::{PosExt, StateExt};
    use soulshale_data::block::property::{LEVEL, ORIENTATION};
    use soulshale_data::block::values::FrontAndTop;
    let mut level = level(blocks::CRAFTER, On(EventKind::InventoryMoveItem, |_, _| {}));
    let state = blocks::CRAFTER.default_state();
    let state = state.set(ORIENTATION, FrontAndTop::DownEast);
    let mut data = (*crate::menu::tests::install_data()).clone();
    let wheat = items::WHEAT.info().compostable.to_owned();
    let one = crate::block::composter::IntProvider::Constant(1);
    data.compostables.insert(wheat, one);
    level.set_game_data(Some(Arc::new(data)));
    level.set_block(POS, state, update::ALL);
    level.set_block(POS.below(), blocks::COMPOSTER.default_state(), update::ALL);
    put(&mut level, 0, ItemStack::new(items::HAY_BLOCK.0, 2));
    crate::block::crafter::tick(&mut level, state, POS);
    assert_eq!(level.block(POS.below()).get(LEVEL), Some(1));
    let ground: Vec<_> = level.entities.store.ids().collect();
    let ground = ground.into_iter().filter_map(|id| level.entities.item(id));
    assert_eq!(ground.map(|i| i.stack.count).sum::<i32>(), 8);
}

/// A plugin that reads the crafter as its result spawns.
struct AsItSpawns;

impl GameHooks for AsItSpawns {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::EntitySpawn
    }

    fn event(&self, world: crate::hooks::HookWorld<'_>, _: &mut Event) {
        assert_eq!(slots(world.level.expect("level"))[0].count, 4);
    }
}

#[test]
fn a_crafter_whose_ingredients_go_as_it_ejects_doubles_nothing() {
    use EventKind::InventoryMoveItem as Move;
    let taken = ejected(Move, true, |level, _| put(level, 0, ItemStack::EMPTY));
    assert_eq!(taken, (0, 0, 0));
    let taken = ejected(Move, true, |level, ev| {
        put(level, 0, ItemStack::EMPTY);
        ev.cancelled = true;
    });
    assert_eq!(taken, (0, 0, 0));
    // As the result spawns, only what the craft leaves is there to take.
    let mut level = level(blocks::CRAFTER, On(EventKind::CrafterCraft, |_, _| {}));
    level.set_hooks(Arc::new(AsItSpawns));
    put(&mut level, 0, ItemStack::new(items::OAK_LOG.0, 5));
    let state = level.block(POS);
    crate::block::crafter::tick(&mut level, state, POS);
    assert_eq!(slots(&level)[0].count, 4);
}

/// dropped.
fn cooked(on: fn(&mut Level, &mut Event)) -> (ItemStack, usize) {
    let mut level = level(blocks::CAMPFIRE, On(EventKind::CampfireCook, on));
    if let Some(BlockEntity::Campfire(c)) = level.block_entity_mut(POS) {
        c.items[0] = ItemStack::new(items::BEEF.0, 1);
        (c.progress[0], c.time[0]) = (599, 600);
    }
    level.tick_block_entities();
    let slot = food(&mut level).clone();
    let ids: Vec<_> = level.entities.store.ids().collect();
    let dropped = ids
        .into_iter()
        .filter(|&id| level.entities.item(id).is_some());
    (slot, dropped.count())
}

fn food(level: &mut Level) -> &mut ItemStack {
    match level.block_entity_mut(POS) {
        Some(BlockEntity::Campfire(c)) => &mut c.items[0],
        _ => panic!("campfire"),
    }
}

#[test]
fn a_campfire_goes_on_with_what_its_handler_left() {
    let beef = ItemStack::new(items::BEEF.0, 1);
    assert_eq!(cooked(|_, _| {}), (ItemStack::EMPTY, 1));
    assert_eq!(cooked(|_, ev| ev.cancelled = true), (beef, 0));
    // Food a handler took out is not there cooked as well.
    let taken = cooked(|level, _| *food(level) = ItemStack::EMPTY);
    assert_eq!(taken, (ItemStack::EMPTY, 0));
}
