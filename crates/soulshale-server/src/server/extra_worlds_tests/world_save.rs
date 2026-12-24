use super::*;

#[test]
fn explicit_world_saves_preserve_player_reloads_with_auto_save_off() {
    use soulshale_data::item::ids::OAK_LOG;
    use soulshale_game::inventory::PlayerInventory;
    use soulshale_game::item::ItemStack;
    use soulshale_plugin_host::GlobalWorlds;

    let (dir, mut server) = start("world-save", "[extra-worlds.lobby]\ngenerator = \"void\"\n");
    let global = server.global.clone();
    let level = &global.world.level;
    level
        .auto_save
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let journal = level.writer().journal().unwrap();
    let uuid = 0x1234;
    let _inbound = server.join_unread("Traveller", uuid, None, 2);
    server.step_until_held(WorldId(0), uuid);
    let main = handle(&server.services(), WorldId(0));
    let lobby = handle(
        &server.services(),
        global.world.dimensions.world("minecraft:lobby").unwrap(),
    );
    let disk = PlayerDataStore::files(level.data.dir());
    let on_disk = || PlayerInventory::load(&disk.load(uuid).unwrap().unwrap().other).items[0].count;
    let set = |world: &mut ServerWorld, count| {
        let entities = &mut world.level_mut().entities;
        let id = entities.player_by_uuid(uuid).unwrap();
        entities.player_mut(id).unwrap().inventory.items[0] = ItemStack::new(OAK_LOG.0, count);
    };
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        let world = worlds.world(0).unwrap();
        set(world, 1);
        assert!(world.save_player_data(&global, uuid).unwrap());
        set(world, 6);
        worlds.save_now(lobby, true).unwrap();
        assert_eq!(on_disk(), 1);
        worlds.save_now(main, true).unwrap();
        assert_eq!(on_disk(), 6);
        set(worlds.world(0).unwrap(), 4);
        worlds.save_now(main, false).unwrap();
    }
    server.commit_transfers(false);
    assert!(level.writer().barrier());
    assert_eq!(on_disk(), 4);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        set(worlds.world(0).unwrap(), 2);
        worlds.save_now(main, false).unwrap();
        journal.link(0);
        assert_eq!(worlds.save_now(main, true), Err(status::DENIED));
    }
    server.commit_transfers(false);
    assert!(level.writer().barrier());
    assert!(journal.independent(0).is_ok());
    assert_eq!(on_disk(), 2);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        let world = worlds.world(0).unwrap();
        assert!(world.reload_player(&global, uuid).unwrap());
        let id = world.entities().player_by_uuid(uuid).unwrap();
        assert_eq!(
            world.entities().player(id).unwrap().inventory.items[0].count,
            1
        );
        set(world, 3);
        assert!(world.save_player_data(&global, uuid).unwrap());
        assert_eq!(on_disk(), 3);
        // Reading back the same stacks changes no equipment (no EntityEquipmentChangedEvent).
        let player = |world: &mut ServerWorld| {
            let entities = &mut world.level_mut().entities;
            let id = entities.player_by_uuid(uuid).unwrap();
            entities
                .player_mut(id)
                .unwrap()
                .equipment_changes(None)
                .len()
        };
        assert_eq!(player(world), 1);
        assert!(world.reload_player(&global, uuid).unwrap());
        assert_eq!(player(world), 0);
    }
    assert_eq!(
        server.player_store.load_for_reload(uuid).unwrap(),
        disk.load(uuid).unwrap()
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A save goes over the values of the save before: what the player no longer has must leave the
/// file, or it comes back with the next join (an inventory kept at an earlier death, the parrot
/// that flew off the shoulder).
#[test]
fn values_a_player_no_longer_has_leave_its_file() {
    use soulshale_game::survival::Survival;
    use soulshale_nbt::{Compound, Tag};
    use soulshale_plugin_host::GlobalWorlds as _;

    let (dir, mut server) = start("player-values", "");
    let global = server.global.clone();
    let uuid = 0x1235;
    let _inbound = server.join_unread("Changing", uuid, None, 2);
    server.step_until_held(WorldId(0), uuid);
    let disk = PlayerDataStore::files(global.world.level.data.dir());
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let world = worlds.world(0).unwrap();
    let mut save = |change: &dyn Fn(&mut Survival)| {
        let entities = &mut world.level_mut().entities;
        let id = entities.player_by_uuid(uuid).unwrap();
        change(&mut entities.player_mut(id).unwrap().survival);
        assert!(world.save_player_data(&global, uuid).unwrap());
        disk.load(uuid).unwrap().unwrap().other
    };
    let place = || Tag::List(soulshale_nbt::List(vec![Tag::Double(1.0); 3]));
    let mut parrot = Compound::new();
    parrot.insert("id", "minecraft:parrot");
    let mut values = Compound::new();
    values.insert("Health", Tag::Float(0.0));
    values.insert("soulshale:keep_inventory", Tag::Byte(1));
    values.insert("soulshale:death_levels", Tag::IntArray(Vec::new()));
    values.insert("ShoulderEntityLeft", Tag::Compound(parrot.clone()));
    values.insert("ShoulderEntityRight", Tag::Compound(parrot));
    values.insert("raid_omen_position", Tag::IntArray(vec![1, 2, 3]));
    values.insert("entered_nether_pos", place());
    values.insert("last_explosion_impact_pos", place());
    values.insert("Paper.Origin", place());
    values.insert("Bukkit.MaxAirSupply", Tag::Int(600));
    values.insert("Silent", Tag::Byte(1));
    let first = save(&|survival| *survival = Survival::load(&values));
    let then = save(&|survival| *survival = Survival::default());
    for (key, _) in values.iter().filter(|(key, _)| *key != "Health") {
        assert!(first.get(key).is_some(), "{key} is saved");
        assert!(then.get(key).is_none(), "{key} is gone");
    }
    drop(worlds);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// `/save-off` holds back the chunks only (`ServerLevel.noSave`): the file of a player that
/// leaves is written at once, no region file changes, and the player joins with that state.
#[test]
fn a_player_that_leaves_after_save_off_is_on_disk() {
    use super::travel::on;
    use soulshale_data::item::ids::OAK_LOG;
    use soulshale_game::inventory::PlayerInventory;
    use soulshale_game::item::ItemStack;
    use soulshale_plugin_host::GlobalWorlds;
    use std::sync::atomic::Ordering;

    fn regions(dir: &std::path::Path, out: &mut Vec<(PathBuf, std::time::SystemTime, u64)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                regions(&path, out);
            } else {
                let meta = fs::metadata(&path).unwrap();
                out.push((path, meta.modified().unwrap(), meta.len()));
            }
        }
        out.sort();
    }

    let (dir, mut server) = start("save-off", "");
    let global = server.global.clone();
    let level = &global.world.level;
    let uuid = 0x2395;
    let disk = PlayerDataStore::files(level.data.dir());
    let on_disk = || {
        let data = disk.load(uuid).unwrap()?;
        Some(PlayerInventory::load(&data.other).items[0].count)
    };
    let held = |server: &mut Server, set: Option<i32>| {
        on(server, WorldId(0), |w| {
            let entities = &mut w.level_mut().entities;
            let id = entities.player_by_uuid(uuid).unwrap();
            let slot = &mut entities.player_mut(id).unwrap().inventory.items[0];
            if let Some(count) = set {
                *slot = ItemStack::new(OAK_LOG.0, count);
            }
            slot.count
        })
    };
    let leave = |server: &mut Server| {
        let deadline = Instant::now() + WAIT;
        while (server.holds_player(WorldId(0), uuid) || !server.player_store.on_disk(uuid))
            && Instant::now() < deadline
        {
            server.step_once();
        }
        assert!(!server.holds_player(WorldId(0), uuid));
    };
    let inbound = server.join_unread("Seller", uuid, None, 2);
    server.step_until_held(WorldId(0), uuid);
    held(&mut server, Some(5));
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.save_players_now().unwrap();
    }
    assert_eq!(on_disk(), Some(5));

    level.auto_save.store(false, Ordering::Relaxed);
    let world = level.data.dir().join("dimensions");
    let mut before = Vec::new();
    regions(&world, &mut before);
    held(&mut server, Some(2));
    drop(inbound);
    leave(&mut server);
    assert_eq!(on_disk(), Some(2));
    let mut after = Vec::new();
    regions(&world, &mut after);
    assert_eq!(before, after);

    let saved = server.player_store.load(uuid).unwrap();
    let inbound = server.join_saved("Seller", uuid, None, 2, saved, None);
    server.step_until_held(WorldId(0), uuid);
    assert_eq!(held(&mut server, None), 2);
    held(&mut server, Some(1));
    level.auto_save.store(true, Ordering::Relaxed);
    drop(inbound);
    leave(&mut server);
    assert_eq!(on_disk(), Some(1));
    server.shutdown();
    assert_eq!(on_disk(), Some(1));
    let _ = fs::remove_dir_all(&dir);
}

/// `PlayerList.removeAll` at the stop: an ender pearl the player owns in another world goes
/// to the player's data with it, not into that world's chunks apart from its owner.
#[test]
fn stop_saves_ender_pearls_owned_in_other_worlds() {
    use soulshale_nbt::{Compound, List, Tag};

    let (dir, mut server) = start("stop-pearls", "");
    let global = server.global.clone();
    let frame = server.frame.clone();
    let nether = global
        .world
        .dimensions
        .world("minecraft:the_nether")
        .expect("the nether");
    let uuid = 0x1234;
    let _inbound = server.join_unread("Traveller", uuid, None, 2);
    server.step_until_held(WorldId(0), uuid);
    let mut pearl = Compound::new();
    pearl.insert("id", Tag::String("minecraft:ender_pearl".to_owned()));
    pearl.insert(
        "Pos",
        Tag::List(List(vec![
            Tag::Double(0.5),
            Tag::Double(100.0),
            Tag::Double(0.5),
        ])),
    );
    pearl.insert("UUID", Tag::uuid(0x5678));
    pearl.insert("Owner", Tag::uuid(uuid));
    pearl.insert(
        soulshale_game::mob::DIMENSION_TAG,
        Tag::String("minecraft:the_nether".to_owned()),
    );
    match &mut server.worlds {
        Worlds::Sequential(worlds) => worlds[nether.index()]
            .as_mut()
            .expect("the nether is loaded")
            .load_pearls(&global, &frame, vec![pearl]),
        Worlds::Parallel(_) => unreachable!("sequential test server"),
    }
    if let Worlds::Sequential(worlds) = &server.worlds {
        let nether = worlds[nether.index()]
            .as_ref()
            .expect("the nether is loaded");
        assert_eq!(nether.level().entities.all_missiles().count(), 1);
    }
    let disk = PlayerDataStore::files(global.world.level.data.dir());
    server.shutdown();
    let data = disk.load(uuid).unwrap().expect("the player's data");
    let Some(Tag::List(pearls)) = data.other.get("ender_pearls") else {
        panic!("no ender pearls saved: {:?}", data.other);
    };
    let dimensions: Vec<_> = pearls
        .0
        .iter()
        .filter_map(Tag::as_compound)
        .map(|p| p.get(soulshale_game::mob::DIMENSION_TAG).cloned())
        .collect();
    assert_eq!(
        dimensions,
        [Some(Tag::String("minecraft:the_nether".to_owned()))]
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Paper's `Player.loadData` (`Entity.load`): the saved position and game mode replace the live
/// ones without a word to the client, so its next move puts the player back where it stands.
#[test]
fn a_reload_moves_no_client() {
    use soulshale_base::Vec3;
    use soulshale_config::GameMode;
    use soulshale_game::item::ItemStack;
    use soulshale_plugin_host::GlobalWorlds;

    let (dir, mut server) = start("reload-position", "");
    let global = server.global.clone();
    let uuid = 0x4321;
    let _inbound = server.join_unread("Reloaded", uuid, None, 2);
    server.step_until_held(WorldId(0), uuid);
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let world = worlds.world(0).unwrap();
    let id = world.entities().player_by_uuid(uuid).unwrap();
    let saved = world.entities().store.get(id).unwrap().pos();
    let saved_mode = world.entities().player(id).unwrap().game_mode;
    assert!(world.save_player_data(&global, uuid).unwrap());

    let entities = &mut world.level_mut().entities;
    let moved = Vec3::new(saved.x + 5.0, saved.y, saved.z);
    entities.store.get_mut(id).unwrap().set_pos(moved);
    let player = entities.player_mut(id).unwrap();
    player.game_mode = GameMode::Spectator;
    let teleport = player.connection.movement.pending_teleport().map(|t| t.0);
    let carried = ItemStack::new(soulshale_data::item::ids::OAK_LOG.0, 7);
    player.inventory.menu.carried = carried.clone();
    assert!(world.reload_player(&global, uuid).unwrap());

    let entities = world.entities();
    assert_eq!(entities.store.get(id).unwrap().pos(), saved);
    let player = entities.player(id).unwrap();
    assert_eq!(player.game_mode, saved_mode);
    assert_eq!(player.inventory.menu.carried, carried);
    let pending = player.connection.movement.pending_teleport().map(|t| t.0);
    assert_eq!(pending, teleport, "the reload teleports the client");
    drop(worlds);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn failed_save_keeps_a_lent_world_and_its_generation() {
    use soulshale_plugin_host::GlobalWorlds;

    let (dir, mut server) = start(
        "save-failure",
        "[performance.tick]\nparallel-dimensions = true\n\n[extra-worlds.lobby]\ngenerator = \"void\"\n\n[extra-worlds.other]\ngenerator = \"void\"\n",
    );
    let dims = server.global.world.dimensions.clone();
    let other = dims.world("minecraft:other").unwrap();
    let other = WorldHandle {
        index: u32::from(other.0),
        generation: dims.generation(other).unwrap(),
    };
    let id = dims.world("minecraft:lobby").unwrap();
    let generation = dims.generation(id).unwrap();
    let handle = WorldHandle {
        index: u32::from(id.0),
        generation,
    };
    let level = &server.global.world.level;
    let path = level.data.dir().join("level.dat");
    level.writer().flush();
    if path.exists() {
        fs::remove_file(&path).unwrap();
    }
    fs::create_dir_all(&path).unwrap();
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        assert_eq!(worlds.unload_now(handle, true), Err(status::ERROR));
        assert!(dims.is_loaded(id));
        assert_eq!(dims.generation(id), Some(generation));
        // Without a save the failed file, which is not the world's, does not keep it.
        assert_eq!(worlds.unload_now(other, false), Ok(()));
    }
    assert!(server.handle().run_in_world(id, |_| {}));
    fs::remove_dir(&path).unwrap();
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.save_players_now().unwrap();
        worlds.save_now(handle, false).unwrap();
        worlds.unload_now(handle, true).unwrap();
        assert!(!dims.is_loaded(id));
        assert_ne!(dims.generation(id), Some(generation));
        assert_eq!(worlds.save_now(handle, true), Err(status::NOT_FOUND));
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
