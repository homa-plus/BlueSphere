//! Dispenser behaviour tests on the flat test world (grass at Y -61).

use soulshale_base::{BlockPos, Direction};
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::ids;
use soulshale_data::block::property::{AGE, CHARGES, DOUBLE_BLOCK_HALF, FACING, HONEY_LEVEL};
use soulshale_data::block::values::DoubleBlockHalf;
use soulshale_data::item::ids as items;

use super::{Behaviour, behaviour_of, tick};
use crate::block::container;
use crate::item::{self, ItemStack};
use crate::level::tests::flat_level;
use crate::level::{Level, update};

const DISPENSER: BlockPos = BlockPos::new(0, -60, 0);
/// The block in front (the dispenser faces east).
const TARGET: BlockPos = BlockPos::new(1, -60, 0);

fn stack(item: soulshale_data::item::ItemId, count: i32) -> ItemStack {
    ItemStack::new(item.0, count)
}

/// A flat level with an east-facing dispenser holding `contents` from slot 0 on.
fn level_with(contents: &[ItemStack]) -> Level {
    let mut level = flat_level();
    let state = ids::DISPENSER.default_state().set(FACING, Direction::East);
    assert!(level.set_block(DISPENSER, state, update::ALL));
    let items = container::items_mut(&mut level, DISPENSER).expect("dispenser block entity");
    for (slot, stack) in items.iter_mut().zip(contents) {
        *slot = stack.clone();
    }
    level
}

/// Runs one dispense.
fn fire(level: &mut Level) {
    let state = level.block(DISPENSER);
    tick(level, state, DISPENSER);
}

fn contents(level: &Level) -> Vec<ItemStack> {
    container::items(level, DISPENSER)
        .expect("dispenser block entity")
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect()
}

fn events(level: &mut Level) -> Vec<i32> {
    level
        .output()
        .level_events
        .iter()
        .map(|e| e.event)
        .collect()
}

fn items_on_ground(level: &Level) -> usize {
    level.entities.all_items().count()
}

#[test]
fn registry_matches_bootstrap() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    assert_eq!(
        behaviour_of(data, &stack(items::ARROW, 1)),
        Behaviour::Projectile
    );
    assert_eq!(
        behaviour_of(data, &stack(items::FIRE_CHARGE, 1)),
        Behaviour::Projectile
    );
    assert_eq!(
        behaviour_of(data, &stack(items::OAK_BOAT, 1)),
        Behaviour::Boat
    );
    assert_eq!(
        behaviour_of(data, &stack(items::HOPPER_MINECART, 1)),
        Behaviour::Minecart
    );
    assert_eq!(
        behaviour_of(data, &stack(items::COD_BUCKET, 1)),
        Behaviour::FilledBucket
    );
    assert_eq!(
        behaviour_of(data, &stack(items::PIG_SPAWN_EGG, 1)),
        Behaviour::SpawnEgg
    );
    assert_eq!(
        behaviour_of(data, &stack(items::WATER_BUCKET, 1)),
        Behaviour::FilledBucket
    );
    assert_eq!(
        behaviour_of(data, &stack(items::RED_SHULKER_BOX, 1)),
        Behaviour::ShulkerBox
    );
    assert_eq!(
        behaviour_of(data, &stack(items::IRON_HELMET, 1)),
        Behaviour::Equipment
    );
    assert_eq!(
        behaviour_of(data, &stack(items::SADDLE, 1)),
        Behaviour::Equipment
    );
    assert_eq!(
        behaviour_of(data, &stack(items::STONE, 1)),
        Behaviour::Default
    );
}

#[test]
fn fallback_items_drop() {
    let mut level = level_with(&[stack(items::OAK_BOAT, 2)]);
    fire(&mut level);
    assert_eq!(contents(&level), vec![stack(items::OAK_BOAT, 1)]);
    assert_eq!(items_on_ground(&level), 1);
    // 26.4 `place_boat` without water fails and `drop_item` drops it: the smoke, then the
    // dispense sound, once.
    assert_eq!(events(&mut level), vec![2000, 1000]);
}

#[test]
fn water_bucket_places_water_and_keeps_the_bucket() {
    let mut level = level_with(&[stack(items::WATER_BUCKET, 1)]);
    fire(&mut level);
    assert!(level.block(TARGET).is(ids::WATER));
    assert_eq!(contents(&level), vec![stack(items::BUCKET, 1)]);
}

#[test]
fn empty_bucket_picks_up_a_source_into_a_free_slot() {
    let mut level = level_with(&[stack(items::BUCKET, 2)]);
    level.set_block(TARGET, ids::WATER.default_state(), update::ALL);
    fire(&mut level);
    assert!(level.block(TARGET).is_air());
    assert_eq!(
        contents(&level),
        vec![stack(items::BUCKET, 1), stack(items::WATER_BUCKET, 1)]
    );

    // Nothing to pick up: the bucket drops.
    let mut level = level_with(&[stack(items::BUCKET, 1)]);
    fire(&mut level);
    assert_eq!(items_on_ground(&level), 1);
    let got = &contents(&level);
    assert!(got.is_empty(), "{got:?}");
}

#[test]
fn tnt_is_primed_in_front() {
    let mut level = level_with(&[stack(items::TNT, 1)]);
    fire(&mut level);
    let got = &contents(&level);
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(level.entities.all_tnts().count(), 1);

    let mut level = level_with(&[stack(items::TNT, 1)]);
    level.settings.tnt_explodes = false;
    fire(&mut level);
    assert_eq!(contents(&level), vec![stack(items::TNT, 1)]);
    assert_eq!(events(&mut level), vec![1001, 2000]);
}

#[test]
fn bone_meal_grows_crops_and_fails_on_stone() {
    let mut level = level_with(&[stack(items::BONE_MEAL, 2)]);
    level.set_block(TARGET.below(), ids::FARMLAND.default_state(), update::ALL);
    level.set_block(TARGET, ids::WHEAT.default_state(), update::ALL);
    fire(&mut level);
    let age = level.block(TARGET).get(AGE).unwrap_or(0);
    assert!((2..=5).contains(&age), "age {age}");
    assert_eq!(contents(&level), vec![stack(items::BONE_MEAL, 1)]);
    assert!(events(&mut level).contains(&1505));

    level.set_block(TARGET, ids::STONE.default_state(), update::ALL);
    level.output().level_events.clear();
    fire(&mut level);
    assert_eq!(contents(&level), vec![stack(items::BONE_MEAL, 1)]);
    assert_eq!(events(&mut level), vec![1001, 2000]);
}

#[test]
fn bone_meal_turns_grass_into_tall_grass() {
    let mut level = level_with(&[stack(items::BONE_MEAL, 1)]);
    level.set_block(TARGET, ids::SHORT_GRASS.default_state(), update::ALL);
    fire(&mut level);
    assert!(level.block(TARGET).is(ids::TALL_GRASS));
    assert!(level.block(TARGET.above()).is(ids::TALL_GRASS));
    assert_eq!(
        level.block(TARGET.above()).get(DOUBLE_BLOCK_HALF),
        Some(DoubleBlockHalf::Upper)
    );
}

#[test]
fn flint_and_steel_lights_fire_and_wears_out() {
    let mut level = level_with(&[stack(items::FLINT_AND_STEEL, 1)]);
    fire(&mut level);
    assert!(level.block(TARGET).is(ids::FIRE));
    let left = contents(&level);
    assert_eq!(item::damage(&left[0]), 1);
}

/// Refuses every fire.
struct NoFire;

impl crate::hooks::GameHooks for NoFire {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::BlockIgnite
    }

    fn event(&self, _: crate::hooks::HookWorld<'_>, event: &mut crate::hooks::Event) {
        assert_eq!((event.pos, event.player), (TARGET, 0));
        let dispenser = crate::hooks::Place::at(crate::game_events::center(DISPENSER));
        assert_eq!(
            (event.flags, event.from),
            (1, dispenser),
            "lit by the dispenser"
        );
        event.cancelled = true;
    }
}

/// As on Paper the refused fire still wears the item.
#[test]
fn a_plugin_can_refuse_the_fire_of_a_dispenser() {
    let mut level = level_with(&[stack(items::FLINT_AND_STEEL, 1)]);
    level.set_hooks(std::sync::Arc::new(NoFire));
    fire(&mut level);
    assert!(level.block(TARGET).is_air());
    assert_eq!(item::damage(&contents(&level)[0]), 1);
}

#[test]
fn shears_harvest_a_full_beehive() {
    let mut level = level_with(&[stack(items::SHEARS, 1)]);
    let hive = ids::BEEHIVE.default_state().set(HONEY_LEVEL, 5);
    level.set_block(TARGET, hive, update::ALL);
    fire(&mut level);
    assert_eq!(level.block(TARGET).get(HONEY_LEVEL), Some(0));
    assert_eq!(items_on_ground(&level), 1);
    assert_eq!(item::damage(&contents(&level)[0]), 1);
    // An empty hive: the shears fail and keep their durability.
    level.output().level_events.clear();
    fire(&mut level);
    assert_eq!(item::damage(&contents(&level)[0]), 1);
    assert_eq!(events(&mut level), vec![1001, 2000]);
}

#[test]
fn honeycomb_waxes_copper_and_glowstone_charges_anchors() {
    let mut level = level_with(&[stack(items::HONEYCOMB, 1)]);
    let stairs = ids::EXPOSED_CUT_COPPER_STAIRS
        .default_state()
        .set(FACING, Direction::South);
    level.set_block(TARGET, stairs, update::ALL);
    fire(&mut level);
    let got = &contents(&level);
    assert!(got.is_empty(), "{got:?}");
    let waxed = level.block(TARGET);
    assert!(waxed.is(ids::WAXED_EXPOSED_CUT_COPPER_STAIRS));
    assert_eq!(waxed.get(FACING), Some(Direction::South));

    let mut level = level_with(&[stack(items::GLOWSTONE, 1)]);
    level.set_block(TARGET, ids::RESPAWN_ANCHOR.default_state(), update::ALL);
    fire(&mut level);
    assert_eq!(level.block(TARGET).get(CHARGES), Some(1));
    let got = &contents(&level);
    assert!(got.is_empty(), "{got:?}");
}

#[test]
fn glass_bottle_fills_with_water() {
    let mut level = level_with(&[stack(items::GLASS_BOTTLE, 2)]);
    level.set_block(TARGET, ids::WATER.default_state(), update::ALL);
    fire(&mut level);
    let left = contents(&level);
    assert_eq!(left.len(), 2);
    assert_eq!(left[0], stack(items::GLASS_BOTTLE, 1));
    assert_eq!(item::item_id(&left[1]), items::POTION);
    assert_eq!(
        crate::recipe::potion_of(&left[1]),
        soulshale_data::registry::POTION.id("minecraft:water")
    );
    // The water stays.
    assert!(level.block(TARGET).is(ids::WATER));
}

#[test]
fn shulker_box_is_placed_with_its_name() {
    let mut boxed = stack(items::BLUE_SHULKER_BOX, 1);
    let name = soulshale_protocol::text::Component::text("Loot");
    let mut bytes = Vec::new();
    soulshale_protocol::codec::Encode::encode(&name, &mut bytes);
    boxed.patch_mut().set(
        soulshale_protocol::components::ids::CUSTOM_NAME,
        bytes.into(),
    );
    let mut level = level_with(&[boxed]);
    fire(&mut level);
    let placed = level.block(TARGET);
    assert!(placed.is(ids::BLUE_SHULKER_BOX));
    // The block below the target is not empty: the box is placed on the up face.
    assert_eq!(placed.get(FACING), Some(Direction::Up));
    let got = &contents(&level);
    assert!(got.is_empty(), "{got:?}");
    match level.block_entity(TARGET) {
        Some(crate::level::BlockEntity::Container(c)) => assert!(c.custom_name.is_some()),
        other => panic!("no shulker box block entity: {other:?}"),
    }
    // Occupied target: the next box fails and stays.
    container::items_mut(&mut level, DISPENSER).unwrap()[0] = stack(items::BLUE_SHULKER_BOX, 1);
    level.output().level_events.clear();
    fire(&mut level);
    assert_eq!(contents(&level).len(), 1);
    assert_eq!(events(&mut level), vec![1001, 2000]);
}

#[test]
fn water_potion_makes_mud() {
    let mut potion = stack(items::POTION, 1);
    let water = soulshale_data::registry::POTION
        .id("minecraft:water")
        .unwrap();
    potion.patch_mut().set(
        soulshale_protocol::components::ids::POTION_CONTENTS,
        crate::recipe::potion_contents(water),
    );
    let mut level = level_with(&[potion]);
    level.set_block(TARGET, ids::DIRT.default_state(), update::ALL);
    fire(&mut level);
    assert!(level.block(TARGET).is(ids::MUD));
    assert_eq!(contents(&level), vec![stack(items::GLASS_BOTTLE, 1)]);
}

#[test]
fn copper_chests_keep_their_contents_when_waxed() {
    let mut level = flat_level();
    let pos = BlockPos::new(3, -60, 3);
    level.set_block(pos, ids::COPPER_CHEST.default_state(), update::ALL);
    container::items_mut(&mut level, pos).unwrap()[0] = stack(items::DIAMOND, 3);
    let waxed = super::waxed(level.block(pos)).unwrap();
    level.set_block_and_update(pos, waxed);
    assert!(level.block(pos).is(ids::WAXED_COPPER_CHEST));
    assert_eq!(
        container::items(&level, pos).unwrap()[0],
        stack(items::DIAMOND, 3)
    );
    assert_eq!(items_on_ground(&level), 0);
}

/// A `BLOCK_DISPENSE` handler that runs `write` on the lent level, counting it as a plugin
/// write (as the server's write path does).
struct OnDispense(fn(&mut Level));

impl crate::hooks::GameHooks for OnDispense {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::BlockDispense
    }

    fn event_level(&self, lent: &mut crate::hooks::LentLevel<'_>, _: &mut crate::hooks::Event) {
        (self.0)(lent.level);
        lent.level.note_plugin_write();
    }
}

/// A handler that takes the stack out of the dispenser: nothing is dispensed from the copy read
/// before the event, and the slot stays as the handler left it.
#[test]
fn dispense_handler_that_takes_the_stack_dispenses_nothing() {
    let mut level = level_with(&[stack(items::STONE, 5)]);
    level.set_hooks(std::sync::Arc::new(OnDispense(|level| {
        if let Some(slot) = container::items_mut(level, DISPENSER).and_then(|s| s.first_mut()) {
            *slot = ItemStack::EMPTY;
        }
    })));
    fire(&mut level);
    assert_eq!(contents(&level), Vec::new());
    assert_eq!(items_on_ground(&level), 0);
}

/// A handler that writes a block elsewhere: the dispense goes on as without the write.
#[test]
fn dispense_handler_that_writes_elsewhere_dispenses() {
    let mut level = level_with(&[stack(items::STONE, 5)]);
    level.set_hooks(std::sync::Arc::new(OnDispense(|level| {
        level.set_block(
            BlockPos::new(5, -60, 5),
            ids::STONE.default_state(),
            update::ALL,
        );
    })));
    fire(&mut level);
    assert_eq!(contents(&level), vec![stack(items::STONE, 4)]);
    assert_eq!(items_on_ground(&level), 1);
}

/// Runs `.0` on the lent level in every handler of the event before a dispense, as a plugin's write.
struct BeforeDispense(fn(&mut Level));

impl crate::hooks::GameHooks for BeforeDispense {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::BlockPreDispense
    }

    fn event_level(&self, lent: &mut crate::hooks::LentLevel<'_>, _: &mut crate::hooks::Event) {
        (self.0)(lent.level);
        lent.level.note_plugin_write();
    }
}

/// Handlers of the event before a dispense write the world inside it, as on Paper. A slot they
/// changed dispenses nothing: no copy of the stack read before comes out or goes back.
#[test]
fn a_changed_slot_dispenses_no_stack_read_before_the_event() {
    let mut level = level_with(&[stack(items::STONE, 3)]);
    level.set_hooks(std::sync::Arc::new(BeforeDispense(|level| {
        level.set_block(TARGET.above(), ids::STONE.default_state(), update::ALL);
    })));
    fire(&mut level);
    assert_eq!(level.block(TARGET.above()), ids::STONE.default_state());
    assert_eq!(contents(&level), [stack(items::STONE, 2)]);
    assert_eq!(items_on_ground(&level), 1);

    let mut level = level_with(&[stack(items::STONE, 3)]);
    level.set_hooks(std::sync::Arc::new(BeforeDispense(|level| {
        let items = container::items_mut(level, DISPENSER).expect("dispenser block entity");
        items[0] = ItemStack::EMPTY;
    })));
    fire(&mut level);
    assert_eq!(contents(&level), []);
    assert_eq!(items_on_ground(&level), 0);
}

/// Runs `.1` on every event of the kind `.0`, as a plugin's handler.
struct OnEvent(crate::hooks::EventKind, fn(&mut crate::hooks::Event));

impl crate::hooks::GameHooks for OnEvent {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == self.0
    }

    fn event(&self, _: crate::hooks::HookWorld<'_>, ev: &mut crate::hooks::Event) {
        (self.1)(ev);
    }

    fn event_level(&self, _: &mut crate::hooks::LentLevel<'_>, ev: &mut crate::hooks::Event) {
        (self.1)(ev);
    }
}

/// A level as [`level_with`] whose dispenses `handler` changes.
fn level_changing(contents: &[ItemStack], handler: fn(&mut crate::hooks::Event)) -> Level {
    let mut level = level_with(contents);
    let kind = crate::hooks::EventKind::BlockDispense;
    level.set_hooks(std::sync::Arc::new(OnEvent(kind, handler)));
    level
}

#[test]
fn an_empty_dispenser_is_silent_when_a_plugin_says_so() {
    let mut level = level_with(&[]);
    fire(&mut level);
    assert_eq!(events(&mut level), vec![1001]);

    let mut level = level_with(&[]);
    let kind = crate::hooks::EventKind::BlockFailedDispense;
    level.set_hooks(std::sync::Arc::new(OnEvent(kind, |ev| ev.cancelled = true)));
    fire(&mut level);
    assert_eq!(events(&mut level), Vec::<i32>::new());
}

/// The velocity of the event is the movement of an item and the place of TNT.
#[test]
fn plugins_choose_the_velocity_of_a_dispense() {
    let mut level = level_changing(&[stack(items::STONE, 2)], |ev| {
        assert_ne!(ev.to.pos, [0.0; 3], "the movement drawn before the event");
        ev.to.pos = [0.0, 0.5, 0.25];
    });
    fire(&mut level);
    let id = level.entities.all_items().next().expect("an item").0;
    let item = level.entities.store.get(id).expect("the item's entity");
    assert_eq!(item.velocity(), soulshale_base::Vec3::new(0.0, 0.5, 0.25));

    let mut level = level_changing(&[stack(items::TNT, 1)], |ev| {
        assert_eq!(ev.to.pos, [1.5, -60.0, 0.5]);
        ev.to.pos = [4.5, -58.0, 3.5];
    });
    fire(&mut level);
    let mut found = Vec::new();
    let around = soulshale_base::Aabb::of_block(BlockPos::new(4, -58, 3));
    let store = &level.entities.store;
    store.for_each_in(&around, false, |id| found.push(id));
    let at = found.first().and_then(|&id| store.get(id)).map(|e| e.pos());
    assert_eq!(at, Some(soulshale_base::Vec3::new(4.5, -58.0, 3.5)));
    assert_eq!(contents(&level), Vec::new());
}

/// Another item of the same behaviour drops for one of the slot, one of another behaviour goes out
/// in its own way and the slot keeps its stack: neither copies an item of the dispenser.
#[test]
fn a_replaced_drop_uses_up_one_item() {
    let mut level = level_changing(&[stack(items::STONE, 3)], |ev| {
        ev.item_out = Some(crate::hooks::item_snbt(&stack(items::EMERALD, 2)));
    });
    fire(&mut level);
    assert_eq!(contents(&level), vec![stack(items::STONE, 2)]);
    assert_eq!(items_on_ground(&level), 1);

    let mut level = level_changing(&[stack(items::STONE, 3)], |ev| {
        ev.item_out = Some(crate::hooks::item_snbt(&stack(items::WATER_BUCKET, 2)));
    });
    fire(&mut level);
    assert!(level.block(TARGET).is(ids::WATER));
    assert_eq!(contents(&level), vec![stack(items::STONE, 3)]);
    assert_eq!(items_on_ground(&level), 0);
}

/// What finds nothing to act on in front drops: the event has the movement of the item then, not
/// the place of the block (a plugin that doubles it does not shoot the item away).
#[test]
fn the_event_of_a_fallback_has_the_movement_of_the_drop() {
    for item in [
        items::GLASS_BOTTLE,
        items::BUCKET,
        items::HONEYCOMB,
        items::CHEST,
        items::IRON_HELMET,
        items::MINECART,
        items::OAK_BOAT,
    ] {
        let mut level = level_changing(&[stack(item, 1)], |ev| {
            assert!(ev.to.pos[1].abs() < 1.0, "a movement, not a place");
            ev.to.pos = [0.0, 0.5, 0.25];
        });
        fire(&mut level);
        let id = level.entities.all_items().next().expect("an item").0;
        let dropped = level.entities.store.get(id).expect("the item's entity");
        let expected = soulshale_base::Vec3::new(0.0, 0.5, 0.25);
        assert_eq!(dropped.velocity(), expected, "{}", item.name());
    }
}

/// A plugin that hears `BLOCK_FERTILIZE` and lets it pass or cancels it.
struct Fertilize {
    cancel: bool,
    at: std::sync::Mutex<Vec<BlockPos>>,
}

impl crate::hooks::GameHooks for Fertilize {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::BlockFertilize
    }

    fn event(&self, _: crate::hooks::HookWorld<'_>, event: &mut crate::hooks::Event) {
        self.at.lock().expect("one thread").push(event.pos);
        event.cancelled = self.cancel;
    }
}

/// A `GROWTH_BLOCKS` a plugin cancels: a dispenser uses the bone meal up, and shows it.
#[test]
fn a_dispenser_uses_up_cancelled_growth() {
    for cancel in [false, true] {
        let mut level = level_with(&[stack(items::BONE_MEAL, 2)]);
        level.set_block(TARGET, ids::ROOTED_DIRT.default_state(), update::ALL);
        level.set_block(TARGET.below(), ids::AIR.default_state(), update::ALL);
        let kind = crate::hooks::EventKind::GrowthBlocks;
        let handler: fn(&mut crate::hooks::Event) = if cancel {
            |ev| ev.cancelled = true
        } else {
            |ev| assert_eq!(ev.cause, crate::hooks::codes::grow_cause::DISPENSER)
        };
        level.set_hooks(std::sync::Arc::new(OnEvent(kind, handler)));
        fire(&mut level);
        assert_eq!(level.block(TARGET.below()).is_air(), cancel);
        assert_eq!(contents(&level), vec![stack(items::BONE_MEAL, 1)]);
        assert!(events(&mut level).contains(&1505));
    }
}

/// `BLOCK_FERTILIZE` fires once for bone meal in water too, and a cancelled one grows nothing:
/// not in the water next to the block either. A dispenser uses the bone meal up all the same
/// (Paper's `GrowPlantDispenseBehavior`).
#[test]
fn plugins_hear_and_cancel_bone_meal_in_water_and_next_to_it() {
    let bank = TARGET.above();
    let (ground, side) = (TARGET.below(), Direction::North);
    for cancel in [false, true] {
        let on = || {
            std::sync::Arc::new(Fertilize {
                cancel,
                at: std::sync::Mutex::default(),
            })
        };
        let seagrass = |level: &Level, around: BlockPos| {
            (-8..=8).any(|x| {
                (-8..=8).any(|z| {
                    (-1..=1).any(|y| level.block(around.offset(x, y, z)).is(ids::SEAGRASS))
                })
            })
        };

        let mut level = level_with(&[stack(items::BONE_MEAL, 2)]);
        level.set_block(TARGET, ids::WATER.default_state(), update::ALL);
        let hooks = on();
        level.set_hooks(hooks.clone());
        fire(&mut level);
        assert_eq!(*hooks.at.lock().expect("one thread"), [TARGET]);
        assert_eq!(seagrass(&level, TARGET), !cancel);
        assert_eq!(contents(&level), vec![stack(items::BONE_MEAL, 1)]);
        assert!(events(&mut level).contains(&1505));

        // The plugin function, on the ground below the water.
        let mut level = flat_level();
        level.set_block(TARGET, ids::WATER.default_state(), update::ALL);
        let hooks = on();
        level.set_hooks(hooks.clone());
        let used = crate::block::bonemeal_apply(&mut level, ground, Direction::Up);
        assert_eq!(used, !cancel);
        assert_eq!(*hooks.at.lock().expect("one thread"), [ground]);
        assert_eq!(seagrass(&level, TARGET), !cancel);

        // A grass block, a target itself, clicked at the side the water is at.
        let mut level = flat_level();
        let water = TARGET.relative(side);
        level.set_block(TARGET, ids::GRASS_BLOCK.default_state(), update::ALL);
        level.set_block(water, ids::WATER.default_state(), update::ALL);
        let hooks = on();
        level.set_hooks(hooks.clone());
        assert!(level.block(bank).is_air());
        let used = crate::block::bonemeal_apply(&mut level, TARGET, side);
        assert_eq!(used, !cancel);
        assert_eq!(*hooks.at.lock().expect("one thread"), [TARGET]);
        assert!(!seagrass(&level, TARGET));
    }
}

/// Counts what the slots hold as the dispensed thing joins the world, and cancels it with `cancels`.
struct AsItGoes {
    cancels: bool,
    seen: std::sync::Mutex<Vec<i32>>,
}

impl crate::hooks::GameHooks for AsItGoes {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        use crate::hooks::EventKind as K;
        matches!(kind, K::ProjectileLaunch | K::EntitySpawn)
    }

    fn event(&self, world: crate::hooks::HookWorld<'_>, ev: &mut crate::hooks::Event) {
        let slots = contents(world.level.expect("a level"));
        let count = slots.iter().map(|s| s.count).sum();
        self.seen.lock().expect("seen").push(count);
        ev.cancelled = self.cancels;
    }

    fn slots_wait(&self, pos: BlockPos) -> bool {
        self.cancels && pos == DISPENSER
    }
}

/// The item that goes out is no more in its slot when plugins hear of it, so none can take it there
/// too; one that did not go out drops when a plugin's write to the slots waits.
#[test]
fn plugins_do_not_see_the_dispensed_item_in_its_slot() {
    for (item, events) in [
        (items::STONE, 1),
        (items::SNOWBALL, 2),
        (items::ARROW, 2),
        (items::FIREWORK_ROCKET, 2),
        (items::SPLASH_POTION, 2),
        (items::PIG_SPAWN_EGG, 1),
    ] {
        for cancels in [false, true] {
            let mut level = level_with(&[stack(item, 5)]);
            let hooks = std::sync::Arc::new(AsItGoes {
                cancels,
                seen: std::sync::Mutex::default(),
            });
            level.set_hooks(std::sync::Arc::clone(&hooks) as _);
            fire(&mut level);
            let seen = hooks.seen.lock().expect("seen").clone();
            assert!(seen.iter().all(|&count| count == 4), "{item:?}: {seen:?}");
            // The egg of a cancelled spawn is not used up: it drops, which plugins hear as well.
            let egg = cancels && item == items::PIG_SPAWN_EGG;
            let expected = if egg {
                2
            } else if cancels {
                1
            } else {
                events
            };
            assert_eq!(seen.len(), expected, "{item:?}, cancelled: {cancels}");
            assert_eq!(contents(&level), [stack(item, 4)], "{item:?}");
        }
    }
}
