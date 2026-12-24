use super::*;

#[test]
fn spawn_event_lends_persistent_data_only_for_the_new_entity() {
    use soulshale_game::entities::PERSISTENT_DATA;
    use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld, codes::spawn_reason};

    struct Listener;
    impl GameHooks for Listener {
        fn wants(&self, kind: EventKind) -> bool {
            kind == EventKind::EntitySpawn
        }

        fn event_spawn(&self, world: HookWorld<'_>, event: &mut Event, data: &mut Compound) {
            let stacks = crate::items::Stacks::default();
            let uuid = event.entity;
            let mut view = LevelView::new(world, 0, 0, &stacks).with_entity_data(uuid, data);
            assert!(view.owns(&soulshale_plugin_host::api::Subject::Entity(
                Uuid::from_u128(uuid)
            )));
            assert_eq!(view.persistent_mut(1), Err(Error::wrong_owner()));
            let values = view.persistent_mut(uuid).expect("spawn data");
            assert_eq!(values.remove("test:old"), Some(Tag::Int(7)));
            values.insert("test:origin", Tag::Long(42));
            let expected = Compound::new().with("test:origin", Tag::Long(42));
            assert_eq!(view.persistent(uuid), Ok(Some(&expected)));
            let nbt = entity_ops::entity_nbt(&view, uuid).expect("live NBT");
            assert_eq!(nbt.get(PERSISTENT_DATA), Some(&Tag::Compound(expected)));
            event.cancelled = uuid == 3;
        }
    }

    let mut level = crate::test_level::flat_level();
    let pig = |uuid| {
        parse_snbt(&format!(
            r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d],BukkitValues:{{"test:old":7}}}}"#,
            names::entity_type::PIG
        ))
        .expect("pig")
        .with("UUID", Tag::uuid(uuid))
    };
    assert!(level.load_entity(pig(1)));
    level.set_hooks(std::sync::Arc::new(Listener));
    let reason = spawn_reason::NATURAL;
    let id = level.add_fresh_entity(pig(2), 0, reason).expect("spawn");
    let saved = level.save_entity(id).expect("saved pig");
    assert_eq!(
        saved.get(PERSISTENT_DATA),
        Some(&Tag::Compound(
            Compound::new().with("test:origin", Tag::Long(42))
        ))
    );
    assert!(level.load_entity(pig(3)));
    let cancelled = level.entities.store.by_uuid(3).expect("pending");
    assert!(!level.with_spawn_world(|ents, world, _| ents.spawned(world, cancelled, reason, 0)));
    assert!(level.entities.store.by_uuid(3).is_none());
    assert!(level.load_entity(pig(3)));
    let replacement = level.entities.store.by_uuid(3).expect("replacement");
    assert_eq!(
        level.entities.persistent_data(replacement),
        Some(&Compound::new().with("test:old", Tag::Int(7)))
    );
}

#[test]
fn quit_listeners_set_the_players_own_data_and_refuse_world_changes() {
    use soulshale_game::hooks::HookWorld;
    use soulshale_game::player::PlayerData;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let id = level.entities.spawn_player(
        &ids,
        1,
        soulshale_base::Vec3::ZERO,
        Rotation::default(),
        PlayerData::placeholder(),
    );
    let stacks = crate::items::Stacks::default();
    let player = Uuid::from_u128(1);
    {
        // AuthMe restores the walking speed in PlayerQuitEvent: saved with the player after it.
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.peers = Some(&mut level);
        let speed = crate::entity_gaps::float(0.3);
        view.set(player, prop::PLAYER_WALK_SPEED, &speed)
            .expect("walk speed");
        let game_mode = crate::entity_gaps::float(1.0);
        assert_eq!(
            view.set(player, prop::PLAYER_GAME_MODE, &game_mode),
            Err(Error::wrong_owner())
        );
    }
    let p = level.entities.player(id).expect("player");
    assert!((p.survival.abilities.walking_speed - 0.3).abs() < f32::EPSILON);
}

#[test]
fn plugin_teleports_a_player_to_an_unloaded_chunk() {
    use soulshale_game::player::PlayerData;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let id = level.entities.spawn_player(
        &ids,
        1,
        soulshale_base::Vec3::ZERO,
        soulshale_world::entity::Rotation::default(),
        PlayerData::placeholder(),
    );
    // Paper's `Player.teleport` succeeds there too; the chunks load around the player after it.
    let to = soulshale_base::Vec3::new(10_000.5, -60.0, 0.5);
    assert!(!level.is_loaded(soulshale_base::BlockPos::containing(to.x, to.y, to.z)));
    assert!(soulshale_command_exec::exec::teleport_local_player(
        &mut level, id, to, 0.0, 0.0, 0, false
    ));
    assert_eq!(level.entities.store.get(id).expect("player").pos(), to);
}

/// A copy's data keeps `finalizeSpawn` away (no second, random chicken of a jockey); a plain
/// spawn with only the UUID and rotation the layer adds is finalized as `/summon` is.
#[test]
fn only_a_spawn_without_data_is_finalized() {
    let parse = |s: &str| soulshale_nbt::snbt::parse_compound(s).expect("snbt");
    assert!(!carries_data(&Compound::new()));
    assert!(!carries_data(&parse(
        "{UUID:[I;1,2,3,4],Rotation:[90.0f,0.0f]}"
    )));
    assert!(carries_data(&parse(
        "{UUID:[I;1,2,3,4],IsBaby:0b,Health:20.0f}"
    )));
}

/// Inside another player's event (a `BlockBreakEvent`'s listener), `ArmorStand.setJumping` keeps
/// the flag as outside events.
#[test]
fn event_listeners_set_a_mob_flag_of_an_armor_stand() {
    use soulshale_game::hooks::HookWorld;

    let mut level = crate::test_level::flat_level();
    let stand = parse_snbt(&format!(
        r#"{{id:"{}",Pos:[0.5d,-59.0d,0.5d]}}"#,
        names::entity_type::ARMOR_STAND
    ))
    .expect("armor stand")
    .with("UUID", Tag::uuid(5));
    assert!(level.load_entity(stand));
    let stacks = crate::items::Stacks::default();
    {
        let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.peers = Some(&mut level);
        let on = crate::entity_gaps::float(1.0);
        view.set(Uuid::from_u128(5), prop::JUMPING, &on)
            .expect("jumping");
    }
    let id = level.entities.store.by_uuid(5).expect("stand");
    assert!(level.entities.mob(id).expect("a mob").jumping);
}

/// `entities.by_network_id` finds indexed entities (a player) and all others (an item).
#[test]
fn a_network_id_finds_its_entity() {
    use soulshale_base::Vec3;
    use soulshale_game::hooks::HookWorld;
    use soulshale_game::{item::ItemStack, item_entity::ItemData, player::PlayerData};
    use soulshale_world::entity::{NetworkId, Rotation};

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let at = Vec3::new(1.5, -60.0, 1.5);
    let data = PlayerData::placeholder();
    let ents = &mut level.entities;
    let player = ents.spawn_player(&ids, 1, at, Rotation::default(), data);
    let player = ents.store.get(player).expect("player").network_id().0;
    let item = ItemData::new(ItemStack::new(1, 1), 0, None, 0);
    ents.spawn_item(NetworkId(9000), 2, at, Vec3::ZERO, 0.0, item);
    let stacks = crate::items::Stacks::default();
    let view = LevelView::new(HookWorld::entities(&level.entities), 0, 0, &stacks);
    let world = WorldHandle {
        index: 0,
        generation: 0,
    };
    let found = |id| {
        view.by_network_id(world, id)
            .map(soulshale_abi::Uuid::to_u128)
            .ok()
    };
    assert_eq!(found(player), Some(1));
    assert_eq!(found(9000), Some(2));
    assert_eq!(found(9001), None);
}
