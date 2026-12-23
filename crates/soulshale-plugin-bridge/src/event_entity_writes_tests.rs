//! Writes of handlers of an event that lends the world's entities
//! ([`GameHooks::event_entities`](soulshale_game::hooks::GameHooks::event_entities)), such as a
//! player's interaction with an entity: they apply at once, as on Paper.

use soulshale_abi::{Uuid, Vec3};
use soulshale_data::names;
use soulshale_game::hooks::HookWorld;
use soulshale_nbt::Tag;
use soulshale_plugin_host::api::{EntitiesWrite, Owned, Subject};

use crate::LevelView;
use crate::entities::{PersistentData, parse_snbt};

#[test]
fn interact_listeners_move_tag_and_remove_the_clicked_entity() {
    let mut level = crate::test_level::flat_level();
    let pig = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d]}}"#,
        names::entity_type::PIG
    ))
    .expect("pig")
    .with("UUID", Tag::uuid(7));
    assert!(level.load_entity(pig));
    let id = level.entities.store.by_uuid(7).expect("pig");
    let stacks = crate::items::Stacks::default();
    let pig = Uuid::from_u128(7);
    {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        assert!(view.owns(&Subject::Entity(pig)));
        // Villager In A Bucket stops the mob before it stores it in the bucket.
        view.set_velocity(
            pig,
            Vec3 {
                x: 0.0,
                y: 0.5,
                z: 0.0,
            },
        )
        .expect("velocity");
        // CoreProtect tags the entity a player used.
        view.persistent_mut(7)
            .expect("persistent data")
            .insert("test:used", Tag::Int(1));
    }
    assert_eq!(
        level.entities.store.get(id).map(|e| e.velocity().y),
        Some(0.5)
    );
    assert_eq!(
        level
            .entities
            .persistent_data(id)
            .and_then(|d| d.get("test:used")),
        Some(&Tag::Int(1))
    );
    {
        // ClickMobs turns the clicked mob into an item.
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        view.remove(pig).expect("remove");
    }
    assert!(level.entities.store.get(id).is_none());
}

/// Records the `entity_dismount` game events: who got off and where.
#[derive(Default)]
struct Dismounts(std::sync::Mutex<Vec<(u128, [f64; 3])>>);

impl soulshale_game::hooks::GameHooks for Dismounts {
    fn wants(&self, kind: soulshale_game::hooks::EventKind) -> bool {
        kind == soulshale_game::hooks::EventKind::GenericGameEvent
    }

    fn event(&self, _: HookWorld<'_>, event: &mut soulshale_game::hooks::Event) {
        if event.key == "minecraft:entity_dismount" {
            let mut heard = self.0.lock().expect("heard");
            heard.push((event.entity, event.to.pos));
        }
    }
}

/// A ridden vehicle removed in such an event is gone at once and its passengers get off as off
/// a removed vehicle: a living one at the higher of both heights, moved out of the ground, with
/// what rides it still on it; others stay where they are. Each that got off posts one
/// `entity_dismount` at the vehicle once the level has its entities again.
#[test]
fn removing_a_ridden_vehicle_places_its_passengers() {
    let mut level = crate::test_level::flat_level();
    let boat = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-60.3d,0.5d],Passengers:[{{id:"{}",Pos:[0.5d,-60.6d,0.5d],UUID:[I;0,0,0,9],Passengers:[{{id:"{}",Pos:[0.5d,-59.0d,0.5d],UUID:[I;0,0,0,10]}}]}},{{id:"{}",Pos:[0.5d,-60.6d,0.5d],UUID:[I;0,0,0,11]}}]}}"#,
        names::entity_type::OAK_BOAT,
        names::entity_type::ZOMBIE,
        names::entity_type::PIG,
        names::entity_type::TEXT_DISPLAY
    ))
    .expect("boat")
    .with("UUID", Tag::uuid(8));
    assert!(level.load_entity(boat));
    let [boat, zombie, pig, display] =
        [8, 9, 10, 11].map(|uuid| level.entities.store.by_uuid(uuid).expect("entity"));
    for id in [zombie, display] {
        assert_eq!(level.entities.vehicle_of(id), Some(boat));
        let mut e = level.entities.store.get_mut(id).expect("passenger");
        e.set_pos(soulshale_base::Vec3::new(0.5, -60.6, 0.5));
    }
    let heard = std::sync::Arc::new(Dismounts::default());
    level.set_hooks(heard.clone());
    let stacks = crate::items::Stacks::default();
    let mut ents = level.lend_entities();
    {
        let world = HookWorld {
            level: Some(&level),
            ..HookWorld::NONE
        };
        let mut view = LevelView::new(world, 0, 0, &stacks);
        view.lent_entities = Some(&mut ents);
        view.remove(Uuid::from_u128(8)).expect("remove");
    }
    level.return_entities(ents);
    let entities = &level.entities;
    assert!(entities.store.get(boat).is_none());
    for id in [zombie, display] {
        assert_eq!(entities.vehicle_of(id), None);
    }
    assert_eq!(entities.vehicle_of(pig), Some(zombie));
    let y = |id| entities.store.get(id).expect("passenger").pos().y;
    assert!((y(zombie) + 60.0).abs() < 1.0e-3, "zombie at {}", y(zombie));
    assert_eq!(y(display), -60.6);
    level.post_dismounts();
    level.post_dismounts();
    let at = [0.5, -60.3, 0.5];
    assert_eq!(*heard.0.lock().expect("heard"), [(9, at), (11, at)]);
}

/// A dying villager's offers are read from the entities its death event lends next to the
/// level (a block logger reads them in `EntityDeathEvent`), not from the level they are out of.
#[test]
fn merchant_offers_read_from_the_lent_entities() {
    use soulshale_abi::inventories::{Holder, holder};
    use soulshale_plugin_host::api::InventoriesRead;

    let mut level = crate::test_level::flat_level();
    let villager = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d]}}"#,
        names::entity_type::VILLAGER
    ))
    .expect("villager")
    .with("UUID", Tag::uuid(9));
    assert!(level.load_entity(villager));
    let stacks = crate::items::Stacks::default();
    let merchant = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENTITY,
        entity: Uuid::from_u128(9),
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let mut ents = level.lend_entities();
    {
        let mut view = LevelView::new(
            HookWorld {
                level: Some(&level),
                ..HookWorld::NONE
            },
            0,
            0,
            &stacks,
        );
        view.lent_entities = Some(&mut ents);
        let mut offers = 0;
        view.offers(&merchant, &mut |_| offers += 1)
            .expect("offers of the lent villager");
        assert_eq!(offers, 0);
    }
    level.return_entities(ents);
}

/// Villager In A Bucket forgets the clicked villager's home (`setMemory(..., null)`) in its
/// `PlayerInteractAtEntityEvent`: written as outside events, not refused as a number.
#[test]
fn interact_listeners_forget_a_memory_of_the_clicked_villager() {
    use soulshale_abi::entities::prop;
    use soulshale_abi::value_tag;
    use soulshale_game::mob::MemoryType;
    use soulshale_plugin_host::api::keys;

    let mut level = crate::test_level::flat_level();
    let villager = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d],Brain:{{memories:{{"minecraft:home":{{value:{{dimension:"minecraft:overworld",pos:[I;1,-60,2]}}}}}}}}}}"#,
        names::entity_type::VILLAGER
    ))
    .expect("villager")
    .with("UUID", Tag::uuid(11));
    assert!(level.load_entity(villager));
    let id = level.entities.store.by_uuid(11).expect("villager");
    let has_home = |level: &soulshale_game::level::Level| {
        level
            .entities
            .mob(id)
            .and_then(|m| m.brain.as_deref())
            .is_some_and(|b| b.has(MemoryType::Home))
    };
    assert!(has_home(&level));
    let stacks = crate::items::Stacks::default();
    {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        let mut home = super::entity_gaps::float(0.0);
        home.tag = value_tag::KEY;
        home.key = keys::intern("minecraft:home").expect("key");
        view.set(Uuid::from_u128(11), prop::FORGET_MEMORY, &home)
            .expect("forget home");
    }
    assert!(!has_home(&level));
}

/// Loads a mob of `kind` with `uuid` at the level's floor.
fn load_mob(level: &mut soulshale_game::level::Level, kind: &str, uuid: u128) {
    let data = parse_snbt(&format!(r#"{{id:"{kind}",Pos:[0.5d,-59.0d,0.5d]}}"#))
        .expect("mob")
        .with("UUID", Tag::uuid(uuid));
    assert!(level.load_entity(data));
}

/// Writes of a mob's own state that need more than a number (an allay's jukebox, a vex's
/// owner, a slime's wandering) apply at once in an event that lends the entities, as on Paper.
#[test]
fn interact_listeners_set_mob_states_of_each_group() {
    use soulshale_abi::entities::prop;
    use soulshale_abi::value_tag;

    let mut level = crate::test_level::flat_level();
    load_mob(&mut level, names::entity_type::ALLAY, 21);
    load_mob(&mut level, names::entity_type::VEX, 22);
    load_mob(&mut level, names::entity_type::PIG, 23);
    load_mob(&mut level, names::entity_type::SLIME, 24);
    let stacks = crate::items::Stacks::default();
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent_entities = Some(&mut level.entities);
    let jukebox = super::entity_gaps::block(soulshale_base::BlockPos::new(3, -60, 4));
    let owner = super::entity_gaps::uuid(23);
    let wander = super::entity_gaps::flag(true);
    for (entity, p, value) in [
        (21, prop::ALLAY_JUKEBOX, &jukebox),
        (22, prop::VEX_OWNER, &owner),
        (24, prop::CUBE_WANDER, &wander),
    ] {
        view.set(Uuid::from_u128(entity), p, value)
            .unwrap_or_else(|e| panic!("property {p}: {e:?}"));
    }
    let read = |p: u32, entity: u128| {
        super::entity_gaps::get(&view, entity, p)
            .or_else(|| super::mob_state_props::get(&view, entity, p))
            .or_else(|| super::mob_more_props::get(&view, entity, p))
            .expect("a property of the groups")
            .expect("readable")
    };
    let pos = read(prop::ALLAY_JUKEBOX, 21);
    assert_eq!((pos.tag, pos.v.x, pos.v.z), (value_tag::VEC3, 3.0, 4.0));
    assert_eq!(read(prop::VEX_OWNER, 22).uuid.to_u128(), 23);
    assert_eq!(read(prop::CUBE_WANDER, 24).i, 1);
}

/// `/item` has no slot for an allay's inventory (Vanilla), plugins read and write it.
#[test]
fn only_plugins_reach_the_inventory_of_an_allay() {
    let mut level = crate::test_level::flat_level();
    load_mob(&mut level, names::entity_type::ALLAY, 21);
    let id = level.entities.store.by_uuid(21).expect("allay");
    assert!(soulshale_command_exec::items::entity_slot(&level.entities, id, 300).is_none());
    let slot = |name: &str| super::inventories::entity_slot(&level.entities, id, name);
    assert!(slot("mob.inventory.0").is_ok());
    assert!(slot("mob.inventory.1").is_err());
}

/// Keys other servers add to an entity's data (Paper's looting records of a chest minecart) stay
/// on it when a plugin merges them, next to those it had.
#[test]
fn merged_keys_of_other_servers_stay_on_the_entity() {
    let mut level = crate::test_level::flat_level();
    let cart = r#"{id:"minecraft:chest_minecart",Pos:[0.5d,-59.0d,0.5d],Paper.Origin:1b}"#;
    assert!(level.load_entity(parse_snbt(cart).expect("cart").with("UUID", Tag::uuid(31))));
    let id = level.entities.store.by_uuid(31).expect("cart");
    let seeds = soulshale_game::seeds::Seeds::default();
    for looted in [1, 2] {
        let merge = parse_snbt(&format!("{{Bukkit.Looted:{{n:{looted}}}}}")).expect("merge");
        super::entity_ops::merge_nbt_into(&mut level.entities, id, &seeds, None, &merge)
            .expect("merged");
        let now = level.entities.foreign_data(id).expect("kept keys");
        assert_eq!(now.get("Bukkit.Looted"), merge.get("Bukkit.Looted"));
    }
}

/// The pickup delay a handler of a pickup sets counts for that pickup; other entities have none.
#[test]
fn pickup_listeners_set_the_delay_of_the_item() {
    let mut level = crate::test_level::flat_level();
    let item =
        r#"{id:"minecraft:item",Pos:[0.5d,-59.0d,0.5d],Item:{id:"minecraft:stone",count:3}}"#;
    let item = parse_snbt(item).expect("item").with("UUID", Tag::uuid(41));
    assert!(level.load_entity(item));
    load_mob(&mut level, names::entity_type::PIG, 42);
    let id = level.entities.store.by_uuid(41).expect("item");
    let stacks = crate::items::Stacks::default();
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent_entities = Some(&mut level.entities);
    let mut set = |entity| view.merge_nbt(Uuid::from_u128(entity), "{PickupDelay:2000s}");
    set(41).expect("the delay of the item");
    assert!(set(42).is_err());
    let item = level.entities.item(id).expect("item");
    assert_eq!((item.pickup_delay, item.stack.count), (2000, 3));

    // `Item.setItemStack` with no item empties the entity at once; no other entity is one.
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent_entities = Some(&mut level.entities);
    let mut empty = |entity| view.merge_nbt(Uuid::from_u128(entity), "{Item:{}}");
    empty(41).expect("the item is emptied");
    assert!(empty(42).is_err());
    let item = level.entities.item(id).expect("still there");
    assert!(item.stack.is_empty());
}

/// The player whose own action the event is (a `PlayerInteractEntityEvent` of its packets),
/// with its data out of the level: `setKiller` on it waits for the world's next apply point
/// (`WRONG_OWNER` queues it) instead of being refused, then applies once. So does its teleport
/// in an event that cannot move it at once.
#[test]
fn acting_player_is_changed_at_the_next_apply_point() {
    use soulshale_abi::entities::prop;
    use soulshale_game::hooks::{DamageWorld, LentPlay, Place};
    use soulshale_game::inventory::PlayerInventory;
    use soulshale_game::level::Level;
    use soulshale_game::player::PlayerData;
    use soulshale_game::survival::Survival;
    use soulshale_plugin_host::api::write_behind::WriteBehind;
    use soulshale_world::entity::Rotation;

    struct Acting<'l, 'p> {
        level: &'l mut Level,
        uuid: u128,
        inventory: &'p mut PlayerInventory,
        survival: &'p mut Survival,
    }
    impl LentPlay for Acting<'_, '_> {
        fn world(&self) -> HookWorld<'_> {
            HookWorld {
                level: Some(&*self.level),
                ..HookWorld::NONE
            }
            .with_player(self.uuid, self.inventory)
        }
        fn level_mut(&mut self) -> Option<&mut Level> {
            Some(self.level)
        }
        fn inventory_mut(&mut self) -> &mut PlayerInventory {
            self.inventory
        }
        fn level_and_inventory(&mut self) -> Option<(&mut Level, &mut PlayerInventory)> {
            Some((self.level, self.inventory))
        }
        fn survival_mut(&mut self) -> Option<&mut Survival> {
            Some(self.survival)
        }
        fn add_effect(&mut self, _: soulshale_game::effect::EffectInstance) -> Option<bool> {
            None
        }
        fn with_survival(
            &mut self,
            f: &mut dyn FnMut(&soulshale_game::entities::Entities, &mut Survival),
        ) -> bool {
            f(&self.level.entities, self.survival);
            true
        }
        // As in the events that do not lend the packet's movement.
        fn teleport(&mut self, _: Place) -> Option<bool> {
            None
        }
        fn discover(&mut self, _: &str, _: bool) -> Option<bool> {
            None
        }
        fn known_recipes(&self, _: &mut dyn FnMut(&str)) {}
        fn break_block(&mut self, _: u128, _: soulshale_base::BlockPos) -> Option<bool> {
            None
        }
    }

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let mut spawn = |uuid| {
        level.entities.spawn_player(
            &ids,
            uuid,
            soulshale_base::Vec3::ZERO,
            Rotation::default(),
            PlayerData::placeholder(),
        )
    };
    let me = spawn(1);
    spawn(2);
    let stacks = crate::items::Stacks::default();
    let behind = WriteBehind::new(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        false,
    )));
    let killer = || super::entity_gaps::uuid(2);
    let to = soulshale_abi::Location {
        pos: soulshale_abi::Vec3 {
            x: 5.5,
            y: -60.0,
            z: 6.5,
        },
        yaw: 90.0,
        pitch: 0.0,
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
    };
    {
        let row = level.entities.player_row(me).expect("row");
        let mut players = level.entities.lend_players();
        let data = players.get_mut(row).expect("player");
        let mut acting = Acting {
            level: &mut level,
            uuid: 1,
            inventory: &mut data.inventory,
            survival: &mut data.survival,
        };
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.play = Some(&mut acting);
        assert_eq!(
            view.set(Uuid::from_u128(1), prop::KILLER, &killer())
                .map_err(|e| e.code),
            Err(soulshale_abi::status::WRONG_OWNER)
        );
        // What the host does with it: the write waits in the world's queue.
        behind.push(
            Subject::Entity(Uuid::from_u128(1)),
            None,
            Vec::new(),
            Box::new(move |w| EntitiesWrite::set(w, Uuid::from_u128(1), prop::KILLER, &killer())),
        );
        let refused = view.teleport(Uuid::from_u128(1), &to);
        assert_eq!(
            refused.map_err(|e| e.code),
            Err(soulshale_abi::status::WRONG_OWNER)
        );
        behind.push(
            Subject::Entity(Uuid::from_u128(1)),
            None,
            Vec::new(),
            Box::new(move |w| EntitiesWrite::teleport(w, Uuid::from_u128(1), &to)),
        );
        let level = acting.level;
        level.entities.restore_players(players);
    }
    // The apply point lends the whole level again.
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Level(&mut level));
    behind.apply(&mut view, false, None);
    assert!(!behind.is_pending());
    let survival = &level.entities.player(me).expect("player").survival;
    assert_eq!(survival.last_hurt_by_player_uuid, 2);
    assert!(survival.last_hurt_by_player.is_some());
    let at = |level: &Level| level.entities.store.get(me).expect("player").pos();
    assert_eq!(at(&level), soulshale_base::Vec3::new(5.5, -60.0, 6.5));
    // Only once: the next apply point leaves the player where it went since.
    let since = soulshale_base::Vec3::new(1.5, -60.0, 1.5);
    let mut entity = level.entities.store.get_mut(me).expect("player");
    entity.set_pos(since);
    drop(entity);
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Level(&mut level));
    behind.apply(&mut view, false, None);
    assert_eq!(at(&level), since);
}

/// An event that lends the level (a hopper minecart's pickup or move) takes writes into the slots
/// of a container entity at once; one that lends nothing leaves them to the world's queue.
#[test]
fn a_lent_level_takes_writes_into_a_minecarts_slots() {
    use soulshale_abi::inventories::{Holder, SlotContent, holder};
    use soulshale_game::hooks::{DamageWorld, HookWorld};
    use soulshale_plugin_host::api::InventoriesWrite;

    let mut level = crate::test_level::flat_level();
    let cart = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d]}}"#,
        names::entity_type::HOPPER_MINECART
    ))
    .expect("cart")
    .with("UUID", Tag::uuid(7));
    assert!(level.load_entity(cart));
    let id = level.entities.store.by_uuid(7).expect("cart");
    let slots = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENTITY,
        entity: Uuid::from_u128(7),
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let stone = [SlotContent {
        item: u32::from(soulshale_data::item::ids::STONE.0),
        count: 3,
        stack: soulshale_abi::item_stack::EMPTY,
    }];
    let stacks = crate::items::Stacks::default();
    let mut read_only = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let refused = read_only.set_slot_contents(&slots, 1, &stone);
    assert_eq!(
        refused.map_err(|e| e.code),
        Err(soulshale_abi::status::WRONG_OWNER)
    );
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Level(&mut level));
    view.set_slot_contents(&slots, 1, &stone).expect("lent");
    let items = level.entities.container_items(id).expect("slots");
    assert_eq!((items[0].count, items[1].count), (0, 3));
}

/// `PlayerDeathEvent` lends the world as the damage event does: one handler's `setKiller`
/// applies at once, and every later handler of the event reads the new killer.
#[test]
fn death_handlers_read_the_killer_another_set() {
    use soulshale_abi::entities::prop;
    use soulshale_game::hooks::DamageWorld;
    use soulshale_game::player::PlayerData;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    for uuid in [1, 2] {
        level.entities.spawn_player(
            &ids,
            uuid,
            soulshale_base::Vec3::ZERO,
            Rotation::default(),
            PlayerData::placeholder(),
        );
    }
    let stacks = crate::items::Stacks::default();
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
    view.set(
        Uuid::from_u128(1),
        prop::KILLER,
        &super::entity_gaps::uuid(2),
    )
    .expect("set the killer");
    let seen = super::entity_gaps::get(&view, 1, prop::KILLER)
        .expect("a property of the group")
        .expect("readable");
    assert_eq!(seen.uuid.to_u128(), 2);
}

/// `Player.isCollidable()` in `PlayerMoveEvent`: the players' data is out of the level while one
/// of them acts, and the player still collides.
#[test]
fn acting_players_read_whether_they_collide() {
    use soulshale_abi::entities::prop;
    use soulshale_game::player::PlayerData;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let me = level.entities.spawn_player(
        &ids,
        1,
        soulshale_base::Vec3::ZERO,
        Rotation::default(),
        PlayerData::placeholder(),
    );
    let players = level.entities.lend_players();
    let seen = super::paper_props::get(&level.entities, me, prop::COLLIDABLE);
    level.entities.restore_players(players);
    assert_eq!(seen.map(Result::ok), Some(Some(1.0)));
}

/// `load_nbt_bytes` replaces an entity's whole data: what the compound leaves out goes back to
/// its default, the UUID in it is ignored and the `id` of another type changes nothing.
#[test]
fn loaded_data_replaces_the_entitys() {
    let mut level = crate::test_level::flat_level();
    let pig = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d],CustomName:"A",Silent:1b,Tags:["a"]}}"#,
        names::entity_type::PIG
    ))
    .expect("pig")
    .with("UUID", Tag::uuid(7));
    assert!(level.load_entity(pig));
    let id = level.entities.store.by_uuid(7).expect("pig");
    let stacks = crate::items::Stacks::default();
    let load = |level: &mut soulshale_game::level::Level, snbt: &str| {
        let nbt = parse_snbt(snbt).expect("snbt").with("UUID", Tag::uuid(8));
        let mut bytes = Vec::new();
        soulshale_nbt::write::write_named("", &nbt, &mut bytes).expect("nbt");
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.lent_entities = Some(&mut level.entities);
        view.load_nbt_bytes(Uuid::from_u128(7), &bytes)
    };
    let read = |level: &soulshale_game::level::Level| {
        let nbt = soulshale_command_exec::entity_nbt(None, &level.entities, id).expect("pig");
        let x = level.entities.store.get(id).map(|e| e.pos().x);
        let set = |k: &str| nbt.get(k).is_some();
        (set("CustomName"), set("Silent"), set("Tags"), x)
    };
    let before = read(&level);
    assert_eq!(before, (true, true, true, Some(0.5)));
    assert!(load(&mut level, r#"{id:"minecraft:cow",Pos:[4.5d,-59.0d,0.5d]}"#).is_err());
    assert_eq!(read(&level), before);
    load(&mut level, "{Pos:[1e30d,-59.0d,0.5d]}").expect("a position far out is clamped");
    load(&mut level, "{Pos:[4.5d,-59.0d,0.5d],Silent:1b}").expect("load");
    assert_eq!(read(&level), (false, true, false, Some(4.5)));
    assert_eq!(level.entities.store.by_uuid(7), Some(id));
    assert_eq!(level.entities.store.by_uuid(8), None);
}

/// The slots of a chest minecart in an event that lends the entities (it is about to break):
/// what a handler takes out is gone from it at once. Loot not rolled yet stays untouched.
#[test]
fn slots_of_a_lent_minecart_change_at_once() {
    use soulshale_abi::inventories::{Holder, SlotContent, holder};
    use soulshale_plugin_host::api::{InventoriesRead, InventoriesWrite};

    let mut level = crate::test_level::flat_level();
    for (uuid, data) in [
        (31, r#"Items:[{Slot:0b,id:"minecraft:stone",count:3}]"#),
        (32, r#"LootTable:"minecraft:chests/simple_dungeon""#),
    ] {
        let kind = names::entity_type::CHEST_MINECART;
        let cart = parse_snbt(&format!(r#"{{id:"{kind}",Pos:[0.5d,-59.0d,0.5d],{data}}}"#))
            .expect("cart")
            .with("UUID", Tag::uuid(uuid));
        assert!(level.load_entity(cart));
    }
    let slots = |uuid| Holder {
        size: u32::try_from(size_of::<Holder>()).expect("size"),
        kind: holder::ENTITY,
        entity: Uuid::from_u128(uuid),
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let nothing = SlotContent {
        item: 0,
        count: 0,
        stack: soulshale_abi::item_stack::EMPTY,
    };
    let stacks = crate::items::Stacks::default();
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent_entities = Some(&mut level.entities);
    let mut out = [nothing];
    view.rolled_slot_contents(&slots(31), 0, &mut out)
        .expect("read");
    assert_eq!(out[0].count, 3);
    view.set_slot_contents(&slots(31), 0, &[nothing])
        .expect("write");
    view.rolled_slot_contents(&slots(31), 0, &mut out)
        .expect("read");
    assert_eq!(out[0].count, 0);
    assert!(view.set_slot_contents(&slots(31), 27, &[nothing]).is_err());
    assert!(view.set_slot_contents(&slots(32), 0, &[nothing]).is_err());
}
