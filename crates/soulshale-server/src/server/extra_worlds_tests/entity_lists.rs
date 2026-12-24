//! `entities.read_box`, `spawn_list` and `remove_list`: moving, copying and undoing entities with
//! all they carry.

use std::collections::BTreeMap;

use soulshale_abi::blocks::set_mode;
use soulshale_abi::entities::{
    SpawnedEntity, entity_limits,
    remove_list_flag::DISCARD_CONTENTS,
    spawn_list_flag::KEEP_UUIDS,
    spawn_result::{CANCELLED, EXISTS, NOT_LOADED, REFUSED, SPAWNED},
};
use soulshale_abi::{Aabb, BlockPos};
use soulshale_base::ChunkPos;
use soulshale_data::names;
use soulshale_game::entities::Entities;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld, LentLevel};
use soulshale_game::level::Level;
use soulshale_nbt::{Budget, Compound, List, Tag, read::MAX_DEPTH, snbt};
use soulshale_plugin_host::GlobalWorlds;
use soulshale_plugin_host::api::{BlocksWrite, ChunksWrite, EntitiesRead, EntitiesWrite, Result};

use super::*;
use crate::plugins::PluginWorld;

const NOWHERE: BlockPos = BlockPos { x: 0, y: 0, z: 0 };
const EAST: BlockPos = BlockPos { x: 5, ..NOWHERE };
const WEST: BlockPos = BlockPos { x: -5, ..NOWHERE };
const HERE: Aabb = area([0.0, 140.0, 0.0], [5.0, 160.0, 16.0]);
const THERE: Aabb = area([5.0, 140.0, 0.0], [10.0, 160.0, 16.0]);

const fn area(min: [f64; 3], max: [f64; 3]) -> Aabb {
    Aabb {
        min: Vec3 {
            x: min[0],
            y: min[1],
            z: min[2],
        },
        max: Vec3 {
            x: max[0],
            y: max[1],
            z: max[2],
        },
    }
}

/// A server whose overworld keeps some chunks with their entities loaded.
struct Field {
    dir: PathBuf,
    server: Server,
}

impl Field {
    fn new(name: &str) -> Field {
        let (dir, server) = start(name, "");
        let mut field = Field { dir, server };
        let chunks = [
            ChunkPos::new(0, 0),
            ChunkPos::new(1, 0),
            ChunkPos::new(6, 0),
        ];
        field.on(|w| {
            let world = soulshale_plugin_host::api::Owned::handle(w);
            for chunk in chunks {
                ChunksWrite::set_force_loaded(w, world, chunk.x, chunk.z, true).unwrap();
            }
        });
        let deadline = Instant::now() + WAIT;
        while !field.on(|w| chunks.iter().all(|&c| w.0.level().entities_loaded(c))) {
            assert!(Instant::now() < deadline);
            field.server.step_once();
        }
        field
    }

    fn on<R>(&mut self, f: impl FnOnce(&mut PluginWorld<'_>) -> R) -> R {
        let frame = self.server.frame.clone();
        let mut worlds = lent::LentWorlds::new(&mut self.server);
        worlds.lend();
        f(&mut PluginWorld(worlds.world(0).unwrap(), &*frame))
    }

    fn add(&mut self, uuid: u128, data: &str) {
        let data = entity(uuid, data);
        assert!(self.on(|w| w.0.level_mut().load_entity(data)));
    }

    fn read(&mut self, area: Aabb, max: u32) -> Result<Vec<u8>> {
        self.on(|w| w.read_box(handle_of(w), area, max))
    }

    fn remove(&mut self, uuids: &[u128], flags: u32) -> u32 {
        let uuids: Vec<_> = uuids.iter().copied().map(Uuid::from_u128).collect();
        self.on(|w| w.remove_list(handle_of(w), &uuids, flags))
            .unwrap()
    }

    fn spawn(&mut self, list: &[u8], offset: BlockPos, flags: u32) -> Result<Vec<SpawnedEntity>> {
        self.on(|w| spawn(w, list, offset, flags))
    }

    /// Moves the entities of a box as an editor does; `uuids` are all of them.
    fn move_all(&mut self, from: Aabb, uuids: &[u128], by: BlockPos) {
        let list = self.read(from, 100).unwrap();
        assert_eq!(self.remove(uuids, DISCARD_CONTENTS) as usize, uuids.len());
        assert_eq!(self.items(), BTreeMap::new(), "nothing dropped");
        let spawned = self.spawn(&list, by, KEEP_UUIDS).unwrap();
        assert_eq!(results(&spawned), vec![SPAWNED; uuids.len()]);
    }

    /// Every item of the world by its name, in entities and lying around. A leash counts as the
    /// lead it drops.
    fn items(&mut self) -> BTreeMap<String, i64> {
        let mut found = BTreeMap::new();
        self.on(|w| {
            let level = w.0.level();
            for id in level.entities.store.ids() {
                if level.entities.vehicle_of(id).is_none()
                    && let Some(nbt) = level.save_with_passengers(id)
                {
                    count_items(&nbt, &mut found);
                }
            }
        });
        found
    }

    fn end(self) {
        self.server.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn handle_of(w: &PluginWorld<'_>) -> WorldHandle {
    soulshale_plugin_host::api::Owned::handle(w)
}

fn spawn(
    w: &mut PluginWorld<'_>,
    list: &[u8],
    offset: BlockPos,
    flags: u32,
) -> Result<Vec<SpawnedEntity>> {
    let mut out = Vec::new();
    w.spawn_list(handle_of(w), list, offset, flags, &mut |e| out.push(*e))?;
    Ok(out)
}

fn results(spawned: &[SpawnedEntity]) -> Vec<u32> {
    spawned.iter().map(|e| e.result).collect()
}

fn count_items(nbt: &Compound, found: &mut BTreeMap<String, i64>) {
    if let (Some(id), Some(count)) = (nbt.get("id"), nbt.get("count")) {
        let name = id.as_str().unwrap().to_owned();
        *found.entry(name).or_default() += count.as_i64().unwrap();
    }
    if nbt.get("leash").is_some() {
        *found.entry(names::item::LEAD.to_owned()).or_default() += 1;
    }
    for (_, tag) in nbt.iter() {
        match tag {
            Tag::Compound(c) => count_items(c, found),
            Tag::List(l) => {
                let inner = l.0.iter().filter_map(Tag::as_compound);
                inner.for_each(|c| count_items(c, found));
            }
            _ => {}
        }
    }
}

fn entity(uuid: u128, data: &str) -> Compound {
    let data = snbt::parse_compound(&format!("{{{data}}}")).unwrap();
    data.with("UUID", Tag::uuid(uuid))
}

fn parsed(list: &[u8]) -> Vec<Compound> {
    let root = soulshale_nbt::read::read_named(
        &mut &*list,
        &mut Budget::new(u64::from(entity_limits::MAX_LIST_MEMORY), MAX_DEPTH),
    )
    .unwrap();
    let version = soulshale_data::version::DATA_VERSION;
    assert_eq!(root.get("DataVersion"), Some(&Tag::Int(version)));
    let Some(Tag::List(List(entities))) = root.get("entities") else {
        panic!("no entities");
    };
    let entities = entities.iter().filter_map(Tag::as_compound);
    entities.cloned().collect()
}

fn list_of(entities: Vec<Compound>) -> Vec<u8> {
    let entities = List(entities.into_iter().map(Tag::Compound).collect());
    bytes(&Compound::new().with("entities", entities))
}

fn bytes(root: &Compound) -> Vec<u8> {
    let mut out = Vec::new();
    soulshale_nbt::write::write_named("", root, &mut out).unwrap();
    out
}

fn level_entity(level: &Level, uuid: u128) -> soulshale_world::entity::EntityId {
    level.entities.store.by_uuid(uuid).unwrap()
}

/// What an editor moves and brings back is there once: contents of vehicles and of a donkey, and
/// the leads of a post and of another animal.
#[test]
fn moving_and_undoing_neither_doubles_nor_loses_an_item() {
    let mut field = Field::new("entity-list-move");
    let fence = u32::from(soulshale_data::block::ids::OAK_FENCE.default_state().0);
    field.on(|w| {
        for x in [1, 6] {
            let pos = BlockPos { x, y: 150, z: 9 };
            assert!(BlocksWrite::set(w, handle_of(w), pos, fence, set_mode::NO_PHYSICS).unwrap());
        }
    });
    let still = "NoGravity:1b,NoAI:1b,PersistenceRequired:1b";
    let full = |item: &str| format!(r#"Items:[{{Slot:0b,id:"{item}",count:7}}]"#);
    let place = |z: f64| format!("Pos:[2.5d,150.0d,{z}d]");
    for (uuid, kind, item, z) in [
        (1, "minecraft:chest_minecart", "minecraft:diamond", 1.5),
        (2, "minecraft:hopper_minecart", "minecraft:emerald", 3.5),
        (3, "minecraft:oak_chest_boat", "minecraft:gold_ingot", 6.5),
    ] {
        let (place, full) = (place(z), full(item));
        field.add(uuid, &format!(r#"id:"{kind}",{place},{still},{full}"#));
    }
    let (at, full) = (place(9.5), full("minecraft:iron_ingot"));
    field.add(
        4,
        &format!(
            r#"id:"minecraft:donkey",{at},{still},Tame:1b,ChestedHorse:1b,{full},leash:[I;1,150,9]"#
        ),
    );
    let holder = entity(4, "").get("UUID").unwrap().clone();
    let at = place(11.5);
    let pig = entity(5, &format!(r#"id:"minecraft:pig",{at},{still}"#))
        .with("leash", Compound::new().with("UUID", holder));
    assert!(field.on(|w| w.0.level_mut().load_entity(pig)));
    for _ in 0..3 {
        field.server.step_once();
    }
    let before = field.items();
    assert_eq!(before.len(), 5, "{before:?}");
    assert_eq!(before[names::item::LEAD], 2);

    let all = [1, 2, 3, 4, 5];
    for (from, by) in [(HERE, EAST), (THERE, WEST), (HERE, EAST)] {
        field.move_all(from, &all, by);
        assert_eq!(field.items(), before);
        // A leash without its holder drops the lead after 100 ticks.
        for _ in 0..110 {
            field.server.step_once();
        }
        assert_eq!(field.items(), before);
        let held = field.on(|w| {
            let level = w.0.level();
            [4, 5].map(|e| level.entities.is_leashed(level_entity(level, e)))
        });
        assert_eq!(held, [true; 2]);
    }

    // A copy is leashed to the copy; without the donkey the pig is free.
    let list = field.read(THERE, 100).unwrap();
    let copies = field.spawn(&list, WEST, 0).unwrap();
    assert_eq!(results(&copies), [SPAWNED; 5]);
    field.server.step_once();
    let mut twice = before.clone();
    for n in twice.values_mut() {
        *n *= 2;
    }
    assert_eq!(field.items(), twice);
    let pig = parsed(&list).pop().unwrap();
    assert!(pig.get("leash").is_some());
    let alone = field.spawn(&list_of(vec![pig]), WEST, 0).unwrap();
    field.on(|w| {
        let level = w.0.level();
        let of = |e: &SpawnedEntity| level_entity(level, e.uuid.to_u128());
        let holder = level.entities.leash_holder(of(&copies[4]));
        assert_eq!(holder, Some(of(&copies[3])));
        assert!(
            level
                .save_entity(of(&alone[0]))
                .unwrap()
                .get("leash")
                .is_none()
        );
    });

    // Removing a pasted copy without the flag drops what it holds, as `remove` does.
    let cart = copies[0].uuid.to_u128();
    assert_eq!(field.remove(&[cart, 99], 0), 1);
    field.server.step_once();
    assert_eq!(field.items(), twice);
    assert_eq!(
        field.remove(&[copies[1].uuid.to_u128()], DISCARD_CONTENTS),
        1
    );
    field.server.step_once();
    assert_eq!(field.items()["minecraft:emerald"], 7);
    field.end();
}

/// An entity on the border of two boxes is in one of them, with all that rides it; a hanging
/// entity goes along with its wall, however far.
#[test]
fn boxes_side_by_side_give_every_entity_once() {
    let mut field = Field::new("entity-list-box");
    field.add(
        1,
        r#"id:"minecraft:marker",Pos:[16.0d,150.0d,1.0d],data:{a:1b}"#,
    );
    let rider = entity(3, r#"id:"minecraft:pig",Pos:[15.0d,150.5d,3.0d],NoAI:1b"#);
    let boat = entity(
        2,
        r#"id:"minecraft:oak_boat",Pos:[16.0d,150.0d,3.0d],NoGravity:1b"#,
    )
    .with("Passengers", List(vec![Tag::Compound(rider)]));
    assert!(field.on(|w| w.0.level_mut().load_entity(boat)));
    let boxes = [
        area([0.0, 140.0, 0.0], [16.0, 160.0, 16.0]),
        area([16.0, 140.0, 0.0], [32.0, 160.0, 16.0]),
    ];
    let [west, east] = boxes.map(|b| parsed(&field.read(b, 3).unwrap()));
    assert_eq!(west.len(), 0);
    let uuids: Vec<_> = east.iter().filter_map(|e| e.get_uuid("UUID")).collect();
    assert_eq!(uuids, [1, 2]);
    assert_eq!(count_riders(&east[1]), 1);
    assert_eq!(field.read(boxes[1], 2).unwrap_err().code, status::LIMIT);
    let far = area([800.0, 140.0, 0.0], [801.0, 160.0, 16.0]);
    assert_eq!(field.read(far, 3).unwrap_err().code, status::NOT_LOADED);

    let frame = r#"id:"minecraft:item_frame",Pos:[2.5d,150.5d,1.03125d],block_pos:[I;2,150,1],Facing:3b,Fixed:1b,Item:{id:"minecraft:map",count:1}"#;
    field.add(4, frame);
    for x in [1, 100] {
        let list = field.read(HERE, 1).unwrap();
        let moved = field.spawn(&list, BlockPos { x, ..NOWHERE }, 0).unwrap();
        assert_eq!(results(&moved), [SPAWNED]);
        let uuid = moved[0].uuid.to_u128();
        let data = field.on(|w| {
            let level = w.0.level();
            level.save_entity(level_entity(level, uuid)).unwrap()
        });
        assert_eq!(
            data.get("block_pos"),
            Some(&Tag::IntArray(vec![2 + x, 150, 1]))
        );
        assert_eq!(field.remove(&[uuid], 0), 1);
    }
    field.end();
}

fn count_riders(nbt: &Compound) -> usize {
    match nbt.get("Passengers") {
        Some(Tag::List(l)) => l.0.len(),
        _ => 0,
    }
}

/// Cancels the spawn of one entity, and removes one when another spawns or gets off its vehicle.
#[derive(Default)]
struct Meddler {
    cancels: u128,
    removes: Option<(u128, u128)>,
}

impl GameHooks for Meddler {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::EntitySpawn | EventKind::VehicleEnter | EventKind::VehicleExit
        )
    }

    fn event_entities(&self, level: Option<&Level>, entities: &mut Entities, event: &mut Event) {
        // Riders of a list are on already: nobody asks whether they may get on.
        assert_ne!(event.kind, EventKind::VehicleEnter);
        if let Some((exits, goes)) = self.removes
            && event.kind == EventKind::VehicleExit
            && event.entity == exits
        {
            let id = entities.store.by_uuid(goes).unwrap();
            assert!(entities.remove_by_plugin_in(level, id));
        }
    }

    fn event_spawn(&self, _: HookWorld<'_>, event: &mut Event, _: &mut Compound) {
        event.cancelled = event.entity == self.cancels;
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        event.cancelled = event.entity == self.cancels;
        if let Some((spawns, goes)) = self.removes
            && event.entity == spawns
        {
            let id = level_entity(lent.level, goes);
            assert!(lent.level.remove_by_plugin(id));
        }
    }
}

/// A vehicle a plugin keeps out takes its passengers with it; one that is gone meanwhile leaves
/// the passenger it had alone, and the next one is not spawned.
#[test]
fn spawn_handlers_change_what_becomes_of_a_list() {
    let mut field = Field::new("entity-list-events");
    let at = "Pos:[2.5d,150.0d,2.5d],NoGravity:1b,NoAI:1b";
    let on = |uuid, kind: &str, riders: Vec<Compound>| {
        let riders = List(riders.into_iter().map(Tag::Compound).collect());
        entity(uuid, &format!(r#"id:"{kind}",{at}"#)).with("Passengers", riders)
    };
    let boat = on(
        1,
        "oak_boat",
        vec![
            on(2, "minecraft:pig", vec![]),
            on(3, "minecraft:cow", vec![]),
        ],
    );
    let list = list_of(vec![boat, on(4, "minecraft:sheep", vec![])]);
    for (cancels, removes, expected, there) in [
        (
            1,
            None,
            [CANCELLED, CANCELLED, CANCELLED, SPAWNED],
            &[4][..],
        ),
        (2, None, [SPAWNED, CANCELLED, SPAWNED, SPAWNED], &[1, 3, 4]),
        (
            0,
            Some((2, 1)),
            [SPAWNED, SPAWNED, REFUSED, SPAWNED],
            &[2, 4],
        ),
        (0, None, [SPAWNED; 4], &[1, 2, 3, 4]),
    ] {
        let hooks = Arc::new(Meddler { cancels, removes });
        field.on(|w| w.0.level_mut().set_hooks(hooks));
        let spawned = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
        assert_eq!(results(&spawned), expected, "{cancels} {removes:?}");
        let entries: Vec<_> = spawned.iter().map(|e| e.entry).collect();
        assert_eq!(entries, [0, 0, 0, 1]);
        let uuids: Vec<_> = spawned.iter().map(|e| e.uuid.to_u128()).collect();
        assert_eq!(uuids, [1, 2, 3, 4]);
        assert_eq!(field.remove(&[1, 2, 3, 4], 0) as usize, there.len());
    }
    field.end();
}

/// A handler that removes another one of the list lets nothing drop that the list has already, and
/// an item that rides goes along. A team in the data is joined although the entity that had the
/// UUID lost its own.
#[test]
fn what_a_handler_removes_is_not_there_twice() {
    let mut field = Field::new("entity-list-removal");
    let at = |z: f64| format!("Pos:[2.5d,150.0d,{z}d],NoGravity:1b");
    let riders = [
        entity(2, &format!(r#"id:"minecraft:pig",NoAI:1b,{}"#, at(2.5))),
        entity(
            3,
            &format!(
                r#"id:"minecraft:item",Item:{{id:"minecraft:apple",count:3}},{}"#,
                at(2.5)
            ),
        ),
    ];
    let boat = entity(1, &format!(r#"id:"minecraft:oak_boat",{}"#, at(2.5))).with(
        "Passengers",
        List(riders.into_iter().map(Tag::Compound).collect()),
    );
    assert!(field.on(|w| w.0.level_mut().load_entity(boat)));
    let full = r#"Items:[{Slot:0b,id:"minecraft:diamond",count:7}]"#;
    field.add(
        4,
        &format!(r#"id:"minecraft:chest_minecart",{full},{}"#, at(6.5)),
    );
    let before = field.items();
    assert_eq!(before["minecraft:apple"], 3);
    assert_eq!(before["minecraft:diamond"], 7);
    let holder = soulshale_protocol::types::Uuid(4).to_string();
    let team = |field: &mut Field| {
        field.on(|w| {
            let parts = w.1.parts();
            let board = parts.systems.game.scoreboard();
            board.team_of(&holder).map(|team| team.name.clone())
        })
    };
    field.on(|w| {
        let parts = w.1.parts();
        let mut board = parts.systems.game.scoreboard();
        board.add_team("carts");
        board.join_team(&holder, "carts");
    });

    let list = field.read(HERE, 100).unwrap();
    let hooks = Arc::new(Meddler {
        cancels: 0,
        removes: Some((2, 4)),
    });
    field.on(|w| w.0.level_mut().set_hooks(hooks));
    assert_eq!(field.remove(&[1, 2, 3, 4], DISCARD_CONTENTS), 3);
    field.on(|w| w.0.level_mut().set_hooks(Arc::new(Meddler::default())));
    field.server.step_once();
    assert_eq!(field.items(), BTreeMap::new());
    assert_eq!(team(&mut field), None);

    let list: Vec<_> = parsed(&list)
        .into_iter()
        .map(|e| e.with("Team", "carts"))
        .collect();
    let list = list_of(list);
    assert_eq!(
        results(&field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap()),
        [SPAWNED; 4]
    );
    assert_eq!(field.items(), before);
    // Removed and brought back before the world ticks.
    assert_eq!(field.remove(&[1, 2, 3, 4], DISCARD_CONTENTS), 4);
    let back = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
    assert_eq!(results(&back), [SPAWNED; 4]);
    field.server.step_once();
    assert_eq!(field.items(), before);
    assert_eq!(team(&mut field).as_deref(), Some("carts"));
    field.end();
}

/// Of two values of one name only the last counts: nothing comes in with the other one. A block
/// written as a list moves like one written as an array.
#[test]
fn names_given_twice_bring_nothing_in() {
    let mut field = Field::new("entity-list-twice");
    let stand = |uuid| {
        let data = r#"id:"minecraft:armor_stand",Pos:[2.5d,150.0d,2.5d],NoGravity:1b"#;
        entity(uuid, data)
    };
    let mut entries: Vec<(String, Tag)> = Vec::new();
    for rider in [2, 3] {
        let riders = List(vec![Tag::Compound(stand(rider))]);
        entries.push(("Passengers".to_owned(), Tag::List(riders)));
        let leash = Compound::new().with("UUID", Tag::uuid(rider));
        entries.push(("leash".to_owned(), Tag::Compound(leash)));
    }
    let pig = entity(1, r#"id:"minecraft:pig",Pos:[2.5d,150.0d,2.5d],NoAI:1b"#);
    entries.extend(pig.iter().map(|(name, tag)| (name.to_owned(), tag.clone())));
    let list = list_of(vec![Compound::from_unique(entries)]);
    let spawned = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
    let uuids: Vec<_> = spawned.iter().map(|e| e.uuid.to_u128()).collect();
    assert_eq!(uuids, [1, 3]);
    assert!(field.on(|w| w.0.level().entities.store.by_uuid(2).is_none()));
    assert_eq!(field.remove(&uuids, 0), 2);

    let frame = r#"id:"minecraft:item_frame",Pos:[2.5d,150.5d,1.03125d],block_pos:[2,150,1],Facing:3b,Fixed:1b"#;
    let list = list_of(vec![entity(4, frame)]);
    field.spawn(&list, EAST, KEEP_UUIDS).unwrap();
    let data = field.on(|w| {
        let level = w.0.level();
        level.save_entity(level_entity(level, 4)).unwrap()
    });
    assert_eq!(data.get("block_pos"), Some(&Tag::IntArray(vec![7, 150, 1])));
    field.end();
}

/// A full list whose entities all ride one vehicle: each getting on does not go through all the
/// others again.
#[test]
fn many_riders_of_one_vehicle_get_on() {
    let mut field = Field::new("entity-list-riders");
    let marker = |uuid| entity(uuid, r#"id:"minecraft:marker",Pos:[1.5d,150.0d,2.5d]"#);
    let count = u128::from(entity_limits::MAX_LIST_ENTITIES);
    let riders = (2..=count).map(|uuid| Tag::Compound(marker(uuid)));
    let riders = List(riders.collect());
    let list = list_of(vec![marker(1).with("Passengers", riders)]);
    let spawned = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
    assert_eq!(results(&spawned), vec![SPAWNED; spawned.len()]);
    let again = field.read(HERE, entity_limits::MAX_LIST_ENTITIES).unwrap();
    assert_eq!(count_riders(&parsed(&again)[0]), spawned.len() - 1);
    field.end();
}

/// A list with a mistake spawns nothing; an entity that cannot come leaves the others alone.
#[test]
fn a_list_is_checked_before_the_first_spawn() {
    let mut field = Field::new("entity-list-checks");
    let stand = |uuid, x: i32| {
        let data = format!(r#"id:"minecraft:armor_stand",Pos:[{x}.5d,150.0d,2.5d],NoGravity:1b"#);
        entity(uuid, &data)
    };
    let mut without_id = stand(2, 1);
    without_id.remove("id");
    let mut without_pos = stand(2, 1);
    without_pos.remove("Pos");
    let old = Compound::new()
        .with("DataVersion", Tag::Int(3000))
        .with("entities", List(vec![Tag::Compound(stand(1, 1))]));
    let too_many = (0..=entity_limits::MAX_LIST_ENTITIES).map(|i| stand(u128::from(i) + 1, 1));
    for (list, code) in [
        (vec![1, 2, 3], status::INVALID_ARGUMENT),
        (
            list_of(vec![stand(1, 1), without_id]),
            status::INVALID_ARGUMENT,
        ),
        (
            list_of(vec![stand(1, 1), without_pos]),
            status::INVALID_ARGUMENT,
        ),
        (bytes(&old), status::INVALID_ARGUMENT),
        (list_of(too_many.collect()), status::LIMIT),
        (list_of(vec![stand(1, 1), tower(256)]), status::LIMIT),
        (
            vec![0; entity_limits::MAX_LIST_BYTES as usize + 1],
            status::LIMIT,
        ),
    ] {
        assert_eq!(field.spawn(&list, NOWHERE, 0).unwrap_err().code, code);
    }
    assert_eq!(parsed(&field.read(HERE, 1).unwrap()).len(), 0);

    let nothing = entity(6, r#"id:"minecraft:nothing",Pos:[1.5d,150.0d,2.5d]"#);
    let player = entity(7, r#"id:"minecraft:player",Pos:[1.5d,150.0d,2.5d]"#);
    let list = list_of(vec![
        stand(1, 1),
        stand(1, 1),
        stand(3, 800),
        nothing,
        player,
    ]);
    let spawned = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
    assert_eq!(
        results(&spawned),
        [SPAWNED, EXISTS, NOT_LOADED, REFUSED, REFUSED]
    );
    field.remove(&[1], 0);

    // The highest tower a list can hold, there and back.
    let list = list_of(vec![tower(255)]);
    let spawned = field.spawn(&list, NOWHERE, KEEP_UUIDS).unwrap();
    assert_eq!(results(&spawned), vec![SPAWNED; 255]);
    let again = field.read(HERE, 255).unwrap();
    let uuids: Vec<_> = (1..=255).collect();
    assert_eq!(field.remove(&uuids, 0), 255);
    assert_eq!(field.spawn(&again, NOWHERE, KEEP_UUIDS).unwrap().len(), 255);
    field.end();
}

/// Markers on top of each other.
fn tower(height: u128) -> Compound {
    (1..=height)
        .map(|uuid| entity(uuid, r#"id:"minecraft:marker",Pos:[1.5d,150.0d,2.5d]"#))
        .reduce(|rider, vehicle| vehicle.with("Passengers", List(vec![Tag::Compound(rider)])))
        .unwrap()
}
