//! Writes of handlers whose hook site lends the world read-only: the view refuses them whole
//! (`WRONG_OWNER`), the world's queue ([`WriteBehind`]) takes them and applies them at its next
//! apply point, and a taking write whose subject changed since is dropped with the rest of its
//! callback, so nothing is taken twice.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_abi::entities::SpawnSpec;
use soulshale_abi::inventories::{Holder, holder};
use soulshale_abi::{BlockPos, Location, Str, Uuid, Vec3, WorldHandle, item_stack, status};
use soulshale_data::block::BlockId;
use soulshale_data::names;
use soulshale_game::hooks::{DamageWorld, HookWorld};
use soulshale_game::level::Level;
use soulshale_nbt::Tag;
use soulshale_plugin_host::api::write_behind::{Aspect, QueuedWrite, Seen, Take, WriteBehind};
use soulshale_plugin_host::api::{
    BlocksWrite, EntitiesWrite, InventoriesRead, InventoriesWrite, Owned, Subject, keys,
};

use crate::LevelView;
use crate::entities::parse_snbt;
use crate::items::Stacks;

const WORLD: WorldHandle = WorldHandle {
    index: 0,
    generation: 0,
};
const PIG: u128 = 7;
const ITEM: u128 = 8;

fn level_with(entities: &[(u128, &str)]) -> Level {
    let mut level = crate::test_level::flat_level();
    for &(uuid, kind) in entities {
        let data = parse_snbt(&format!(
            r#"{{id:"{kind}",Pos:[0.5d,-59.0d,0.5d],Item:{{id:"minecraft:diamond",count:1}}}}"#
        ))
        .expect("entity")
        .with("UUID", Tag::uuid(uuid));
        assert!(level.load_entity(data));
    }
    level
}

fn velocity(y: f64) -> Vec3 {
    Vec3 { x: 0.0, y, z: 0.0 }
}

fn set_velocity(entity: u128, y: f64) -> QueuedWrite {
    Box::new(move |w| w.set_velocity(Uuid::from_u128(entity), velocity(y)))
}

fn velocity_of(level: &Level, entity: u128) -> Option<f64> {
    let id = level.entities.store.by_uuid(entity)?;
    level.entities.store.get(id).map(|e| e.velocity().y)
}

/// Applies `behind` on the level's entities, lent writable as an apply point lends them.
fn apply(level: &mut Level, stacks: &Stacks, behind: &WriteBehind, held: Option<u128>) {
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, stacks);
    view.lent_entities = Some(&mut level.entities);
    behind.apply(&mut view, false, held);
}

/// [`apply`] on the whole level, which also takes drops.
fn apply_on_level(level: &mut Level, stacks: &Stacks, behind: &WriteBehind, held: Option<u128>) {
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, stacks);
    view.damage = Some(DamageWorld::Level(level));
    behind.apply(&mut view, false, held);
}

/// No write of a read-only view changes anything before it answers `WRONG_OWNER`: the queue
/// then makes the whole write once.
#[test]
fn read_only_view_refuses_writes_whole() {
    let level = level_with(&[(PIG, names::entity_type::PIG)]);
    let stacks = Stacks::default();
    let stone = u32::from(
        BlockId::by_name("minecraft:stone")
            .expect("block")
            .default_state()
            .0,
    );
    let pos = BlockPos { x: 2, y: -59, z: 2 };
    let before = level.block(soulshale_base::BlockPos::new(2, -59, 2));
    let count = level.entities.store.ids().count();
    let mut view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let pig = Uuid::from_u128(PIG);
    let refused = [
        view.set_velocity(pig, velocity(0.5)).map(drop),
        view.remove(pig).map(drop),
        BlocksWrite::set(&mut view, WORLD, pos, stone, 0).map(drop),
        view.merge_nbt(pig, "{NoAI:1b}").map(drop),
    ];
    for result in refused {
        assert_eq!(result.map_err(|e| e.code), Err(status::WRONG_OWNER));
    }
    assert_eq!(velocity_of(&level, PIG), Some(0.0));
    assert_eq!(
        level.block(soulshale_base::BlockPos::new(2, -59, 2)),
        before
    );
    assert_eq!(level.entities.store.ids().count(), count);
}

/// The view of an apply point (the level lent with its entities, as a handover of a step lends
/// it) refuses a write that needs the world's ports before it changes anything: the handover
/// then runs the write once on the whole world.
#[test]
fn step_view_refuses_port_writes_whole() {
    let mut level = level_with(&[(PIG, names::entity_type::PIG)]);
    let count = level.entities.store.ids().count();
    let stacks = Stacks::default();
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Level(&mut level));
    let zombie = SpawnSpec {
        size: u32::try_from(size_of::<SpawnSpec>()).expect("size"),
        kind: keys::intern(names::entity_type::ZOMBIE).expect("key"),
        pos: Vec3 {
            x: 0.5,
            y: -59.0,
            z: 0.5,
        },
        yaw: 0.0,
        pitch: 0.0,
        nbt: Str::new(""),
    };
    let elsewhere = Location {
        world: WorldHandle {
            index: 0,
            generation: 0,
        },
        pos: Vec3 {
            x: 40.5,
            y: -59.0,
            z: 40.5,
        },
        yaw: 0.0,
        pitch: 0.0,
    };
    let pig = Uuid::from_u128(PIG);
    let refused = [
        EntitiesWrite::spawn(&mut view, WORLD, &zombie).map(drop),
        EntitiesWrite::teleport(&mut view, pig, &elsewhere).map(drop),
    ];
    for result in refused {
        assert_eq!(result.map_err(|e| e.code), Err(status::WRONG_OWNER));
    }
    assert_eq!(level.entities.store.ids().count(), count);
    let id = level.entities.store.by_uuid(PIG).expect("pig");
    let pos = level.entities.store.get(id).expect("pig").pos();
    assert_eq!((pos.x, pos.z), (0.5, 0.5));
}

/// Queued writes apply in the order the handlers made them; until then reads see the last
/// queued value; the held player's writes wait with every write after them.
#[test]
fn queued_writes_apply_in_order_after_the_held_entity_returns() {
    let mut level = level_with(&[(PIG, names::entity_type::PIG), (9, names::entity_type::PIG)]);
    let stacks = Stacks::default();
    let due = Arc::new(AtomicBool::new(false));
    let behind = WriteBehind::new(Arc::clone(&due));
    let aspect = Aspect::Velocity(PIG);
    for y in [0.5, 1.0] {
        behind.push(
            Subject::Entity(Uuid::from_u128(PIG)),
            None,
            vec![(aspect.clone(), Seen::Vec3(velocity(y)))],
            set_velocity(PIG, y),
        );
    }
    behind.push(
        Subject::Entity(Uuid::from_u128(9)),
        None,
        Vec::new(),
        set_velocity(9, 2.0),
    );
    assert!(due.load(Ordering::Relaxed));
    let seen = |behind: &WriteBehind| {
        behind.seen(&aspect, |s| match s {
            Seen::Vec3(v) => v.y,
            _ => f64::NAN,
        })
    };
    assert_eq!(seen(&behind), Some(1.0));
    // The pig is held out of the world: nothing applies yet, not even the later write.
    apply(&mut level, &stacks, &behind, Some(PIG));
    assert_eq!(velocity_of(&level, PIG), Some(0.0));
    assert_eq!(velocity_of(&level, 9), Some(0.0));
    assert!(behind.is_pending());
    assert_eq!(seen(&behind), Some(1.0));
    apply(&mut level, &stacks, &behind, None);
    assert_eq!(velocity_of(&level, PIG), Some(1.0));
    assert_eq!(velocity_of(&level, 9), Some(2.0));
    assert!(!behind.is_pending());
    assert_eq!(seen(&behind), None);
}

/// Dupe scenario of `remove`: a handler removes an item entity and moves its item elsewhere
/// in the same callback; the step picks the item up before the apply point. The remove finds
/// the entity gone, so the callback's other writes are dropped too: the item is not given twice.
#[test]
fn remove_of_a_taken_entity_drops_its_callback() {
    let mut level = level_with(&[
        (ITEM, names::entity_type::ITEM),
        (PIG, names::entity_type::PIG),
    ]);
    let stacks = Stacks::default();
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let take = Take::Entity(Uuid::from_u128(ITEM));
    let stamp = {
        let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
        view.stamp(&take).expect("stamp")
    };
    behind.push(
        Subject::Entity(Uuid::from_u128(ITEM)),
        Some((take.clone(), stamp)),
        vec![(Aspect::Location(ITEM), Seen::Removed)],
        Box::new(|w| w.remove(Uuid::from_u128(ITEM))),
    );
    // The rest of the callback: what it does with the taken item.
    behind.push(
        Subject::Entity(Uuid::from_u128(PIG)),
        None,
        Vec::new(),
        set_velocity(PIG, 1.0),
    );
    // A player picks the item up within the step.
    let id = level.entities.store.by_uuid(ITEM).expect("item");
    assert!(level.entities.remove_by_plugin(id));
    apply(&mut level, &stacks, &behind, None);
    assert_eq!(velocity_of(&level, PIG), Some(0.0));
    assert!(!behind.is_pending());

    // Unchanged, the same remove applies.
    let mut level = level_with(&[(ITEM, names::entity_type::ITEM)]);
    let stamp = LevelView::new(HookWorld::of(&level), 0, 0, &stacks)
        .stamp(&take)
        .expect("stamp");
    behind.push(
        Subject::Entity(Uuid::from_u128(ITEM)),
        Some((take, stamp)),
        Vec::new(),
        Box::new(|w| w.remove(Uuid::from_u128(ITEM))),
    );
    apply(&mut level, &stacks, &behind, None);
    assert!(level.entities.store.by_uuid(ITEM).is_none());
}

/// Dupe scenario of `set_slots` (and so of `set_slot` and `set_slot_contents`, which take the
/// same way): a handler reads a chest's stack and writes it doubled; a hopper moves the stack
/// out within the step. The write finds the slot changed and is dropped: the hopper's items
/// are not made again.
#[test]
fn slot_write_over_moved_items_is_dropped() {
    let mut level = crate::test_level::flat_level();
    let stacks = Stacks::default();
    let chest = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::BLOCK,
        entity: Uuid::from_u128(0),
        pos: BlockPos { x: 2, y: -59, z: 2 },
        world: WORLD,
        container: 0,
    };
    level.set_block(
        soulshale_base::BlockPos::new(2, -59, 2),
        soulshale_data::block::ids::CHEST.default_state(),
        3,
    );
    let stone = |count: u8| {
        let data = parse_snbt(&format!(r#"{{id:"minecraft:stone",count:{count}}}"#)).expect("item");
        stacks
            .insert(crate::items::stack_of(&data).expect("stack"))
            .expect("handle")
    };
    let slot = |level: &mut Level| {
        let mut out = [item_stack::EMPTY];
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(level);
        view.slots(&chest, 0, &mut out).expect("slots");
        (out[0] != item_stack::EMPTY).then(|| stacks.get(out[0]).expect("stack").count)
    };
    let write = |level: &mut Level, handle| {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(level);
        view.set_slots(&chest, 0, &[handle]).expect("set");
    };
    write(&mut level, stone(12));
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let take = Take::Slots(chest, 0, 1);
    let stamp = LevelView::new(HookWorld::of(&level), 0, 0, &stacks)
        .stamp(&take)
        .expect("stamp");
    let doubled = stone(24);
    behind.push(
        Subject::from(&chest),
        Some((take, stamp)),
        Vec::new(),
        Box::new(move |w| w.set_slots(&chest, 0, &[doubled])),
    );
    // A hopper takes the stack within the step.
    write(&mut level, item_stack::EMPTY);
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.level_mut = Some(&mut level);
    behind.apply(&mut view, false, None);
    assert_eq!(slot(&mut level), None);
}

/// Stamps of a player's stacks: equal for equal stacks, 0 for a slot a queued write changes.
#[test]
fn player_stamps_name_changed_slots() {
    use soulshale_game::item::ItemStack;
    let stone = |n| ItemStack::new(soulshale_data::item::ids::STONE.0, n);
    let mut inventory = soulshale_game::inventory::PlayerInventory::default();
    let stamps = |inventory: &soulshale_game::inventory::PlayerInventory| {
        let mut out = [0; crate::inventories::STAMPED];
        crate::inventories::stamp_player(inventory, |_| None, &mut out).expect("stamps");
        out
    };
    let empty = stamps(&inventory);
    assert!(empty.iter().all(|&s| s != 0 && s == empty[0]));
    *inventory.get_mut(5).expect("slot") = stone(3);
    *inventory.get_mut(40).expect("off hand") = stone(3);
    *inventory.carried_mut() = stone(4);
    inventory.craft[1] = stone(5);
    inventory.ender_chest[26] = stone(6);
    let now = stamps(&inventory);
    let changed: Vec<usize> = (0..now.len()).filter(|&i| now[i] != empty[i]).collect();
    assert_eq!(changed, [5, 40, 41, 43, 72]);
    assert_eq!(now[5], now[40]);
    assert_ne!(now[5], now[41]);
    let mut long = [0; crate::inventories::STAMPED + 1];
    assert!(crate::inventories::stamp_player(&inventory, |_| None, &mut long).is_err());
}

/// A queued destroy answers from the fluid the block becomes: a block changes, air and a water
/// source stay as they are.
#[test]
fn destroy_answers_from_the_fluid_it_leaves() {
    let level = crate::test_level::flat_level();
    let stacks = Stacks::default();
    let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let state = |name: &str| u32::from(BlockId::by_name(name).expect("block").default_state().0);
    let air = state("minecraft:air");
    assert_eq!(view.destroyed(state("minecraft:stone")), Some(air));
    assert_eq!(view.destroyed(air), Some(air));
    let water = state("minecraft:water");
    assert_eq!(view.destroyed(water), Some(water));
}

/// Writes a step's level cannot make wait for the phase boundary: its flag is set, and the
/// boundary applies them on the whole world.
#[test]
fn writes_the_level_cannot_make_wait_for_the_phase() {
    let mut level = level_with(&[(PIG, names::entity_type::PIG)]);
    let stacks = Stacks::default();
    let slots = crate::world_slots::WorldSlots::default();
    let slot = slots.open(soulshale_server_state::WorldId(0), "overworld", 0);
    slot.writes.push(
        Subject::Entity(Uuid::from_u128(PIG)),
        None,
        Vec::new(),
        set_velocity(PIG, 1.0),
    );
    assert!(slot.due().load(Ordering::Relaxed));
    // A step's apply point on a view that cannot write the entity keeps the write.
    slot.safe_point(
        &mut LevelView::new(HookWorld::of(&level), 0, 0, &stacks),
        false,
        None,
    );
    assert!(!slot.due().load(Ordering::Relaxed));
    assert!(slot.phase().load(Ordering::Relaxed));
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent_entities = Some(&mut level.entities);
    slot.safe_point(&mut view, true, None);
    assert!(!slot.phase().load(Ordering::Relaxed));
    assert_eq!(velocity_of(&level, PIG), Some(1.0));
}

/// Reads that are `[write]` only for the ABI answer from a read-only view: the rod search and
/// a respawn point in loaded chunks; the search around a column may draw from the level's
/// random and needs the world.
#[test]
fn read_only_view_serves_world_reads() {
    use soulshale_plugin_host::api::WorldsWrite;
    let level = crate::test_level::flat_level();
    let stacks = Stacks::default();
    let mut view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let pos = BlockPos { x: 2, y: -60, z: 2 };
    let rod = view.lightning_target(WORLD, pos, true).expect("rod search");
    assert_eq!(rod.tag, soulshale_abi::value_tag::NONE);
    assert_eq!(
        view.lightning_target(WORLD, pos, false)
            .map_err(|e| e.code)
            .err(),
        Some(status::WRONG_OWNER)
    );
    let at = soulshale_abi::Location {
        world: WORLD,
        pos: velocity(-59.0),
        yaw: 0.0,
        pitch: 0.0,
    };
    let respawn = view
        .respawn_position(WORLD, &at, true)
        .expect("forced respawn");
    assert_eq!(respawn.pos.y, -59.0 + 0.1);
    let stone = u32::from(
        BlockId::by_name("minecraft:stone")
            .expect("block")
            .default_state()
            .0,
    );
    let dropper = u32::from(
        BlockId::by_name("minecraft:dropper")
            .expect("block")
            .default_state()
            .0,
    );
    assert_eq!(
        (view.dispenses(stone), view.dispenses(dropper)),
        (Some(false), Some(true))
    );
}

/// A structure search reads the level and the registry tags a hook view holds.
#[test]
fn read_only_view_locates_structures_with_the_tags() {
    use soulshale_plugin_host::api::WorldsWrite;
    let level = crate::test_level::flat_level();
    let stacks = Stacks::default();
    let tags = soulshale_command_exec::systems::GameSystems::new(
        std::path::PathBuf::new(),
        2,
        Arc::new(std::sync::Mutex::new(
            soulshale_game::random_sequences::RandomSequences::new(0),
        )),
    )
    .shared_tags();
    let mut view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let from = BlockPos { x: 0, y: -60, z: 0 };
    let search = |view: &mut LevelView<'_>| {
        view.locate_structure(WORLD, from, "minecraft:village_plains", 4, false)
            .map_err(|e| e.code)
            .err()
    };
    assert_eq!(search(&mut view), Some(status::WRONG_OWNER));
    view.tags = Some(&tags);
    // The flat test level generates no structures.
    assert_eq!(search(&mut view), Some(status::NOT_FOUND));
}

/// A plugin's block write in an event within a step (a fluid spreading, a piston moving) loses
/// to what the step changes afterwards, as on Paper the write comes first: a write of the state
/// the block has is no write at all, and one the step overwrites before the apply point is
/// dropped.
#[test]
fn block_writes_lose_to_the_step_after_them() {
    use soulshale_plugin_host::api::write_behind::Queued;
    let mut level = crate::test_level::flat_level();
    let stacks = Stacks::default();
    let pos = BlockPos { x: 2, y: -59, z: 2 };
    let at = soulshale_base::BlockPos::new(2, -59, 2);
    let state = |name: &str| BlockId::by_name(name).expect("block").default_state();
    let id = |name: &str| u32::from(state(name).0);
    let set = |s: u32| -> Queued {
        (
            None,
            vec![(Aspect::block(pos), Seen::Block(s))],
            Box::new(move |w| BlocksWrite::set(w, WORLD, pos, s, 1).map(drop)),
        )
    };
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let queue = |level: &Level, s: u32| {
        let view = LevelView::new(HookWorld::of(level), 0, 0, &stacks);
        behind
            .queue(&view, Subject::Block(WORLD, pos), "", set(s))
            .expect("queue");
    };
    let apply = |level: &mut Level| {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(level);
        behind.apply(&mut view, false, None);
    };
    // `Block.setBlockData(same, false)` in the event: nothing is queued.
    queue(&level, id("minecraft:air"));
    assert!(!behind.is_pending());
    // A change, and the fluid flows into the block within the step: the fluid stays.
    queue(&level, id("minecraft:stone"));
    assert!(behind.is_pending());
    level.set_block(at, state("minecraft:water"), 3);
    apply(&mut level);
    assert_eq!(level.block(at), state("minecraft:water"));
    assert!(!behind.is_pending());
    // Without a change by the step, the write applies.
    queue(&level, id("minecraft:stone"));
    apply(&mut level);
    assert_eq!(level.block(at), state("minecraft:stone"));
}

/// `setFireTicks(same)` while the entity burns is no write; a change of the fire ticks the
/// burning overwrites before the apply point loses to it.
#[test]
fn fire_ticks_writes_lose_to_burning() {
    use soulshale_abi::entities::prop;
    use soulshale_plugin_host::api::EntitiesRead;
    use soulshale_plugin_host::api::write_behind::Queued;
    use soulshale_plugin_host::api::write_behind::keep::{Keep, KeptValue};
    let mut level = level_with(&[(PIG, names::entity_type::PIG)]);
    let stacks = Stacks::default();
    let pig = Uuid::from_u128(PIG);
    let fire = |level: &mut Level, ticks: i64| {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        let mut value = EntitiesRead::get(&view, pig, prop::FIRE_TICKS).expect("fire ticks");
        value.i = ticks;
        EntitiesWrite::set(&mut view, pig, prop::FIRE_TICKS, &value).expect("set fire ticks");
        value
    };
    let ticks = |level: &Level| {
        let view = LevelView::new(HookWorld::of(level), 0, 0, &stacks);
        EntitiesRead::get(&view, pig, prop::FIRE_TICKS)
            .expect("fire ticks")
            .i
    };
    let set = |value: soulshale_abi::Value| -> Queued {
        let seen = KeptValue::plain(&value).expect("a number");
        let kept = KeptValue::plain(&value).expect("a number");
        (
            None,
            vec![(Aspect::Prop(PIG, prop::FIRE_TICKS), Seen::Value(seen))],
            Box::new(move |w| EntitiesWrite::set(w, pig, prop::FIRE_TICKS, &Keep::lend(&kept))),
        )
    };
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let burning = fire(&mut level, 50);
    let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    behind
        .queue(&view, Subject::Entity(pig), "", set(burning))
        .expect("queue");
    assert!(!behind.is_pending());
    // A plugin that writes every number as a float writes the same value.
    let float = soulshale_abi::Value {
        tag: soulshale_abi::value_tag::FLOAT,
        f: 50.0,
        ..burning
    };
    behind
        .queue(&view, Subject::Entity(pig), "", set(float))
        .expect("queue");
    assert!(!behind.is_pending());
    let more = soulshale_abi::Value { i: 100, ..burning };
    behind
        .queue(&view, Subject::Entity(pig), "", set(more))
        .expect("queue");
    assert!(behind.is_pending());
    // The entity burns on within the step.
    fire(&mut level, 49);
    apply(&mut level, &stacks, &behind, None);
    assert_eq!(ticks(&level), 49);
}

/// An entity removed in an event is gone although the step moves it after that (a seat carried
/// by a player who gets off a vehicle); a teleport queued in the same event loses to the move.
#[test]
fn removal_applies_after_the_step_moved_the_entity() {
    use soulshale_plugin_host::api::write_behind::Queued;
    let mut level = level_with(&[(PIG, names::entity_type::PIG), (9, names::entity_type::PIG)]);
    let stacks = Stacks::default();
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let to = Location {
        world: WORLD,
        pos: velocity(-59.0),
        yaw: 0.0,
        pitch: 0.0,
    };
    let (removed, moved) = (Uuid::from_u128(PIG), Uuid::from_u128(9));
    let writes: [(Uuid, Queued); 2] = [
        (
            removed,
            (
                Some(Take::Entity(removed)),
                vec![(Aspect::Location(PIG), Seen::Removed)],
                Box::new(move |w| EntitiesWrite::remove(w, removed)),
            ),
        ),
        (
            moved,
            (
                None,
                vec![(Aspect::Location(9), Seen::Location(to))],
                Box::new(move |_| panic!("the game's move wins")),
            ),
        ),
    ];
    for (entity, write) in writes {
        let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
        behind
            .queue(&view, Subject::Entity(entity), "", write)
            .expect("queue");
    }
    for entity in [PIG, 9] {
        let id = level.entities.store.by_uuid(entity).expect("pig");
        let mut pig = level.entities.store.get_mut(id).expect("pig");
        pig.set_pos(soulshale_base::Vec3::new(1.5, -59.0, 0.5));
    }
    apply(&mut level, &stacks, &behind, None);
    assert!(level.entities.store.by_uuid(PIG).is_none());
    assert!(level.entities.store.by_uuid(9).is_some());
}

/// An event that lends the entities writes the fire ticks of an item at once: in
/// `EntitiesUnloadEvent` the item is saved right after it.
#[test]
fn events_that_lend_an_item_write_it_at_once() {
    use soulshale_abi::entities::prop;
    use soulshale_plugin_host::api::EntitiesRead;
    let mut level = level_with(&[(ITEM, names::entity_type::ITEM), (9, "minecraft:arrow")]);
    let stacks = Stacks::default();
    for entity in [ITEM, 9].map(Uuid::from_u128) {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        let mut value = EntitiesRead::get(&view, entity, prop::FIRE_TICKS).expect("fire ticks");
        value.i = 60;
        EntitiesWrite::set(&mut view, entity, prop::FIRE_TICKS, &value).expect("at once");
        let fire = EntitiesRead::get(&view, entity, prop::FIRE_TICKS).map(|v| v.i);
        assert_eq!(fire.ok(), Some(60));
    }
}

/// A plugin's drop of `item` (SNBT) as the item entity [`DROPPED`].
fn drop_of(item: &str) -> QueuedWrite {
    let nbt = format!("{{UUID:[I;0,0,0,{DROPPED}],Item:{{{item}}}}}");
    Box::new(move |w| {
        let spec = SpawnSpec {
            size: soulshale_abi::size_of::<SpawnSpec>(),
            kind: keys::intern(names::entity_type::ITEM).expect("key"),
            pos: Vec3 {
                x: 0.5,
                y: -59.0,
                z: 0.5,
            },
            yaw: 0.0,
            pitch: 0.0,
            nbt: Str::new(&nbt),
        };
        EntitiesWrite::spawn(w, WORLD, &spec).map(drop)
    })
}

const DROPPED: u128 = 9;

/// The saved item of the item entity `entity`.
fn lying(level: &Level, entity: u128) -> Option<soulshale_nbt::Compound> {
    let id = level.entities.store.by_uuid(entity)?;
    let item = level.entities.item(id)?;
    Some(crate::items::compound_of(&item.stack))
}

/// A level with the pig and an item entity of `count` diamonds.
fn level_with_diamonds(count: i32) -> (Level, soulshale_world::entity::EntityId) {
    let mut level = level_with(&[
        (ITEM, names::entity_type::ITEM),
        (PIG, names::entity_type::PIG),
    ]);
    level.set_hooks(Arc::new(NoHooks));
    let id = level.entities.store.by_uuid(ITEM).expect("item");
    level.entities.item_mut(id).expect("item").stack.count = count;
    (level, id)
}

/// Queues the removal of the item entity as a handler of an event makes it.
fn queue_removal(level: &Level, stacks: &Stacks, behind: &WriteBehind) {
    let item = Uuid::from_u128(ITEM);
    let view = LevelView::new(HookWorld::of(level), 0, 0, stacks);
    let write: QueuedWrite = Box::new(move |w| w.remove(item));
    let seen = vec![(Aspect::Location(ITEM), Seen::Removed)];
    behind
        .queue(
            &view,
            Subject::Entity(item),
            "",
            (Some(Take::Entity(item)), seen, write),
        )
        .expect("queued");
}

const DIAMOND: &str = r#"id:"minecraft:diamond",count:"#;
const NAMED: &str = r#"id:"minecraft:diamond",components:{"minecraft:custom_name":"Kept"},count:"#;
const BOXED: &str = r#"id:"minecraft:shulker_box",count:1,components:{"minecraft:container":[{slot:0,item:{id:"minecraft:diamond",count:5}}]}"#;

/// What a handler does after it removed the entity of its event, when the game takes the entity
/// out in the same step: all of it applies where nothing of the entity is left (a hit, an
/// explosion); where the game made something of it, only the copies of that are dropped, also for
/// a handler that removed it twice, for writes that wait for a later apply point and for what the
/// handler dropped before the removal.
#[test]
fn writes_after_the_removal_of_a_used_up_entity() {
    use soulshale_game::gameplay_actions::remove_cause::{DISCARD, EXPLODE, HIT, MERGE, PICKUP};
    let two = |item: &str| Some(format!("{item}2"));
    // The cause the game removes two diamonds for, what the plugin drops, what stays of that.
    for (cause, drops, stays) in [
        (HIT, format!("{DIAMOND}2"), two(DIAMOND)),
        (EXPLODE, format!("{DIAMOND}2"), two(DIAMOND)),
        (PICKUP, format!("{DIAMOND}2"), None),
        (MERGE, format!("{DIAMOND}1"), None),
        (DISCARD, format!("{DIAMOND}2"), None),
        (PICKUP, format!("{DIAMOND}6"), Some(format!("{DIAMOND}4"))),
        (PICKUP, format!("{NAMED}2"), two(NAMED)),
        (
            PICKUP,
            r#"id:"minecraft:emerald",count:2"#.into(),
            two(r#"id:"minecraft:emerald",count:"#),
        ),
        (
            PICKUP,
            BOXED.into(),
            Some(BOXED.replace("count:5", "count:3")),
        ),
    ] {
        for (held, first) in [
            (None, false),
            (Some(PIG), false),
            (None, true),
            (Some(PIG), true),
        ] {
            let (mut level, id) = level_with_diamonds(2);
            let stacks = Stacks::default();
            let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
            let drop = || behind.push(Subject::World(WORLD), None, Vec::new(), drop_of(&drops));
            if first {
                drop();
            }
            // The second removal takes nothing more.
            for _ in 0..2 {
                queue_removal(&level, &stacks, &behind);
            }
            behind.push(
                Subject::Entity(Uuid::from_u128(PIG)),
                None,
                Vec::new(),
                set_velocity(PIG, 1.0),
            );
            if !first {
                drop();
            }
            level.entities.despawn_for(id, cause);
            if held.is_some() {
                apply_on_level(&mut level, &stacks, &behind, held);
                assert!(behind.is_pending());
            }
            apply_on_level(&mut level, &stacks, &behind, None);
            assert!(!behind.is_pending());
            assert_eq!(velocity_of(&level, PIG), Some(1.0), "cause {cause}");
            let stays = stays.as_ref().map(|item| {
                let item = parse_snbt(&format!("{{{item}}}")).expect("item");
                crate::items::compound_of(&crate::items::stack_of(&item).expect("stack"))
            });
            assert_eq!(
                lying(&level, DROPPED),
                stays,
                "cause {cause}, {drops}, {first}"
            );
        }
    }
}

/// A write an event could make at once waits when it hands out what a removal of the same
/// callback took or may still take of the entity the game is about to take, and only then. What the
/// game takes of the item until the removal applies (an
/// almost full hopper takes a part) is dropped from it.
#[test]
fn copies_of_a_removed_item_wait_for_what_the_game_takes() {
    for (taken, lies) in [(0, Some(6)), (5, Some(1)), (6, None)] {
        let (mut level, id) = level_with_diamonds(6);
        let stacks = Stacks::default();
        let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
        let waits = |behind: &WriteBehind, level: &Level, item: &str| {
            let view = LevelView::new(HookWorld::of(level), 0, 0, &stacks);
            behind.holds_back(&view, &Subject::World(WORLD), &mut *drop_of(item))
        };
        assert!(!waits(&behind, &level, &format!("{DIAMOND}6")));
        let mut view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
        view.taking = Some(ITEM);
        for (item, copy) in [(DIAMOND, true), (NAMED, false)] {
            let mut write = drop_of(&format!("{item}6"));
            let waits = behind.holds_back(&view, &Subject::World(WORLD), &mut *write);
            assert_eq!(waits, copy, "{item}");
        }
        queue_removal(&level, &stacks, &behind);
        assert!(waits(&behind, &level, &format!("{DIAMOND}1")));
        assert!(waits(&behind, &level, BOXED));
        assert!(!waits(&behind, &level, &format!("{NAMED}6")));
        assert!(!waits(&behind, &level, r#"id:"minecraft:emerald",count:6"#));
        behind.push(
            Subject::World(WORLD),
            None,
            Vec::new(),
            drop_of(&format!("{DIAMOND}6")),
        );
        if taken == 6 {
            let picked = soulshale_game::gameplay_actions::remove_cause::PICKUP;
            level.entities.despawn_for(id, picked);
        } else {
            level.entities.item_mut(id).expect("item").stack.count -= taken;
        }
        // The level's own apply point removes a lying item, so the drop does not wait for the phase.
        apply_on_level(&mut level, &stacks, &behind, None);
        assert!(!behind.is_pending());
        assert!(level.entities.store.by_uuid(ITEM).is_none());
        let left = lying(&level, DROPPED).and_then(|item| item.get("count")?.as_i64());
        assert_eq!(left, lies, "{taken} taken");
    }
}

/// A handler of a player's pickup removes the item at once, and the player gets it all the same:
/// of what the handler drops, only what the player did not get stays.
#[test]
fn copies_of_an_item_removed_at_once_are_what_the_player_took() {
    for (took, lies) in [(0, Some(6)), (5, Some(1)), (6, None)] {
        let (mut level, _) = level_with_diamonds(6);
        let stacks = Stacks::default();
        let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.behind = Some(&behind);
        view.lent_entities = Some(&mut level.entities);
        view.remove(Uuid::from_u128(ITEM)).expect("removed");
        assert!(level.entities.store.by_uuid(ITEM).is_none());
        behind.push(
            Subject::World(WORLD),
            None,
            Vec::new(),
            drop_of(&format!("{DIAMOND}6")),
        );
        if took > 0 {
            level.entities.note_picked_up(ITEM, took);
        }
        apply_on_level(&mut level, &stacks, &behind, None);
        let left = lying(&level, DROPPED).and_then(|item| item.get("count")?.as_i64());
        assert_eq!(left, lies, "{took} taken");
    }
}

/// What an entity is and carries counts wherever it is saved: a falling block's state, which is
/// only a name for a default state, and what a chest boat holds.
#[test]
fn copies_of_what_an_entity_carries_are_found() {
    let mut level = crate::test_level::flat_level();
    for (uuid, data) in [
        (
            1u128,
            r#"id:"minecraft:falling_block",BlockState:"minecraft:sand",Time:1"#,
        ),
        (
            2,
            r#"id:"minecraft:falling_block",BlockState:{id:"minecraft:anvil",properties:{facing:"west"}},Time:1"#,
        ),
        (
            3,
            r#"id:"minecraft:oak_chest_boat",Items:[{Slot:0b,id:"minecraft:gold_ingot",count:5}]"#,
        ),
    ] {
        let data = parse_snbt(&format!("{{{data},Pos:[0.5d,-50.0d,0.5d]}}"))
            .expect("entity")
            .with("UUID", Tag::uuid(uuid));
        assert!(level.load_entity(data));
    }
    let stacks = Stacks::default();
    let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let copies = |entity: u128, item: &str| {
        let mut carried = view
            .carried(&Take::Entity(Uuid::from_u128(entity)))
            .expect("carried");
        let data = parse_snbt(&format!(r#"{{id:"{item}",count:1}}"#)).expect("item");
        let stack = stacks
            .insert(crate::items::stack_of(&data).expect("stack"))
            .expect("handle");
        let mut write: QueuedWrite = Box::new(move |w| w.give(Uuid::from_u128(9), stack));
        !view.copies(&mut *write, &mut carried).names.is_empty()
    };
    let listed = |entity: u128, item: &str| {
        let mut carried = view
            .carried(&Take::Entity(Uuid::from_u128(entity)))
            .expect("carried");
        let list = parse_snbt(&format!(
            r#"{{entities:[{{id:"minecraft:hopper_minecart",Pos:[0.5d,-50.0d,0.5d],Items:[{{Slot:0b,id:"{item}",count:1}}]}}]}}"#
        ))
        .expect("list");
        let mut nbt = Vec::new();
        soulshale_nbt::write::write_named("", &list, &mut nbt).expect("bytes");
        let none = soulshale_abi::BlockPos { x: 0, y: 0, z: 0 };
        let mut write: QueuedWrite =
            Box::new(move |w| w.spawn_list(w.handle(), &nbt, none, 0, &mut |_| {}));
        !view.copies(&mut *write, &mut carried).names.is_empty()
    };
    assert!(listed(3, "minecraft:gold_ingot"));
    assert!(!listed(3, "minecraft:diamond"));
    for (entity, item, copy) in [
        (1, "minecraft:sand", true),
        (1, "minecraft:diamond", false),
        (2, "minecraft:anvil", true),
        (3, "minecraft:gold_ingot", true),
        (3, "minecraft:oak_chest_boat", true),
        (3, "minecraft:diamond", false),
    ] {
        assert_eq!(copies(entity, item), copy, "{entity}: {item}");
    }
}

struct NoHooks;
impl soulshale_game::hooks::GameHooks for NoHooks {}

/// A listener that cancels every spawn.
struct NoSpawns;
impl soulshale_game::hooks::GameHooks for NoSpawns {
    fn wants(&self, kind: soulshale_game::hooks::EventKind) -> bool {
        kind == soulshale_game::hooks::EventKind::EntitySpawn
    }

    fn event(&self, _: HookWorld<'_>, event: &mut soulshale_game::hooks::Event) {
        event.cancelled = true;
    }
}

/// A spawn a listener cancels is told apart from one that fails, which is worth a warning.
#[test]
fn a_cancelled_spawn_is_no_failure() {
    let mut level = level_with(&[]);
    let stacks = Stacks::default();
    let spawn = |level: &mut Level| {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.damage = Some(DamageWorld::Level(level));
        drop_of(r#"id:"minecraft:diamond",count:1"#)(&mut view)
    };
    level.set_hooks(Arc::new(NoSpawns));
    let cancelled = spawn(&mut level).expect_err("cancelled");
    assert!(cancelled.is_cancelled());
    assert_eq!(cancelled.code, status::INVALID_ARGUMENT);
    assert!(lying(&level, DROPPED).is_none());

    level.set_hooks(Arc::new(NoHooks));
    spawn(&mut level).expect("spawned");
    let taken = spawn(&mut level).expect_err("the UUID is taken");
    assert!(!taken.is_cancelled());
    assert_eq!(taken.code, status::INVALID_ARGUMENT);
}

/// A handler writes the slot of the item its event wears: the write replaces the worn item, and
/// what the handler copied before it cleared the slot exists once. The item gone from the slot
/// in the same step still drops the write.
#[test]
fn slot_write_replaces_the_item_that_wore_in_its_event() {
    use soulshale_plugin_host::api::write_behind::Wearing;
    let level_with_cart = || level_with(&[(PIG, names::entity_type::CHEST_MINECART)]);
    let stacks = Stacks::default();
    let cart = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENTITY,
        entity: Uuid::from_u128(PIG),
        pos: BlockPos { x: 0, y: 0, z: 0 },
        world: WORLD,
        container: 0,
    };
    let item =
        |snbt: &str| crate::items::stack_of(&parse_snbt(snbt).expect("item")).expect("stack");
    let pick = |damage: i32| {
        item(&format!(
            r#"{{id:"minecraft:iron_pickaxe",count:1,components:{{"minecraft:damage":{damage}}}}}"#
        ))
    };
    let write = |level: &mut Level, slot: u32, stack| {
        let handle = stacks.insert(stack).expect("handle");
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(level);
        view.set_slots(&cart, slot, &[handle]).expect("set");
    };
    let ids = |level: &mut Level| {
        let mut out = [item_stack::EMPTY; 2];
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(level);
        view.slots(&cart, 0, &mut out).expect("slots");
        out.map(|h| {
            (h != item_stack::EMPTY)
                .then(|| crate::owners::item_stamp(&stacks.get(h).expect("stack")))
        })
    };
    // What the game leaves in the slot, and what the slots hold after the handler copied the
    // item to the next slot and cleared its own.
    let copied = [None, Some(crate::owners::item_stamp(&pick(5)))];
    for (left, expected) in [
        (Some(pick(6)), copied),
        (Some(pick(5)), copied),
        (None, [None, None]),
        (
            Some(item(r#"{id:"minecraft:stone",count:1}"#)),
            [
                Some(crate::owners::item_stamp(&item(
                    r#"{id:"minecraft:stone",count:1}"#,
                ))),
                None,
            ],
        ),
    ] {
        let mut level = level_with_cart();
        write(&mut level, 0, pick(5));
        let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
        let outer = behind.begin_wear(Wearing {
            owner: cart.entity,
            stamp: crate::owners::item_stamp(&pick(5)),
        });
        let copy = stacks.insert(pick(5)).expect("handle");
        {
            let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
            let take = Take::Slots(cart, 0, 2);
            let write: QueuedWrite =
                Box::new(move |w| w.set_slots(&cart, 0, &[item_stack::EMPTY, copy]));
            behind
                .queue(
                    &view,
                    Subject::from(&cart),
                    "",
                    (Some(take), Vec::new(), write),
                )
                .expect("queued");
            let worn = crate::owners::item_stamp(&pick(6));
            behind.end_wear(&view, Some([worn, worn]), outer);
        }
        write(&mut level, 0, left.unwrap_or_default());
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.level_mut = Some(&mut level);
        behind.apply(&mut view, false, None);
        assert_eq!(ids(&mut level), expected);
    }
}
