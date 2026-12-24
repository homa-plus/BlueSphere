//! Chunks an operator chose, removed and put back through `soulshale.trim` on a running server.

use super::travel::on;
use super::*;
use soulshale_abi::menu_targets::{MenuTarget, menu_owner};
use soulshale_abi::trim::trim_keep;
use soulshale_base::ChunkPos;
use soulshale_plugin_bridge::TrimPorts;
use soulshale_plugin_host::api::{BlocksRead, BlocksWrite, ChunksWrite, Result, TrimGlobal};
use soulshale_plugin_host::{GlobalWorlds as _, Text};

const EDITOR: &str = "editor";
/// The chosen chunk, far from every player.
const CHOSEN: ChunkPos = ChunkPos::new(40, 40);
const CHEST: soulshale_abi::BlockPos = soulshale_abi::BlockPos {
    x: 648,
    y: 100,
    z: 648,
};
const HOME: WorldId = WorldId(0);

/// Runs `f` on a thread of its own, as a plugin would, while the server ticks.
fn aside<T: Send + 'static>(
    server: &mut Server,
    f: impl FnOnce(&dyn TrimPorts) -> T + Send + 'static,
) -> T {
    let frame = Arc::clone(server.frame());
    let (tx, rx) = std::sync::mpsc::channel();
    soulshale_platform::thread::named("chosen-chunks".to_owned())
        .spawn(move || {
            let _ = tx.send(f(&*frame));
        })
        .unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match rx.try_recv() {
            Ok(done) => return done,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("the call failed"),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        assert!(Instant::now() < deadline, "the call ends");
        server.step_once();
    }
}

/// Removes `chunks` for the editor: how many went and what became of each. The ticket of a load
/// right before keeps its chunk for two ticks, and a paused server unloads nothing.
fn choose(server: &mut Server, run: &str, chunks: &[ChunkPos]) -> (u64, Vec<u32>) {
    server.set_pause_when_empty(0);
    for _ in 0..2 {
        server.step_once();
    }
    let (run, chunks) = (run.to_owned(), chunks.to_vec());
    aside(server, move |trim| {
        let region = (chunks[0].x >> 5, chunks[0].z >> 5);
        let mut results = vec![u32::MAX; chunks.len()];
        let done = trim
            .remove_chosen(EDITOR, HOME, &run, region, &chunks, &mut results)
            .unwrap();
        assert_eq!(done.gone, 0);
        (done.removed, results)
    })
}

fn new_run(server: &mut Server, plugin: &'static str) -> String {
    aside(server, move |trim| trim.run_create(plugin, HOME)).unwrap()
}

/// Chunks put back and left from the only undo file of `run`.
fn restore(server: &mut Server, run: &str) -> (u64, u64) {
    let run = run.to_owned();
    aside(server, move |trim| {
        assert_eq!(trim.undo_files(EDITOR, HOME, &run).unwrap(), 1);
        let done = trim.restore(EDITOR, HOME, &run, 0).unwrap();
        assert_eq!((done.damaged, done.gone), (0, 0));
        (done.restored, done.present)
    })
}

/// Loads the chosen chunk and sets a chest with `items` in it.
fn set_chest(server: &mut Server, items: &str) {
    let chest = u32::from(soulshale_data::block::ids::CHEST.default_state().0);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    worlds.with_world(0, &mut |w| {
        let home = w.handle();
        ChunksWrite::load(w, home, CHOSEN.x, CHOSEN.z).unwrap();
        let mode = soulshale_abi::blocks::set_mode::NO_PHYSICS;
        BlocksWrite::set(w, home, CHEST, chest, mode).unwrap();
        BlocksWrite::merge_entity_nbt(w, home, CHEST, items).unwrap();
        status::OK
    });
}

/// The data of the chest (empty without one), the chunk loaded for it.
fn chest(server: &mut Server) -> String {
    let mut found = String::new();
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    worlds.with_world(0, &mut |w| {
        let home = w.handle();
        ChunksWrite::load(w, home, CHOSEN.x, CHOSEN.z).unwrap();
        found = BlocksRead::entity_nbt(w, home, CHEST).unwrap_or_default();
        status::OK
    });
    found
}

/// Holds the chosen chunk with a ticket (or no longer), its entities loaded.
fn hold(server: &mut Server, held: bool) {
    on(server, HOME, |w| {
        w.level_mut().set_chunk_forced(CHOSEN, held)
    });
    for _ in 0..5 {
        server.step_once();
    }
}

/// The entities at the chest.
fn entities_there(server: &mut Server) -> usize {
    hold(server, true);
    let found = on(server, HOME, |w| {
        let store = &w.entities().store;
        let near = |v: f64| (v - 648.5).abs() < 8.0;
        let entities = store.ids().filter_map(|id| store.get(id));
        entities
            .filter(|e| near(e.pos().x) && near(e.pos().z))
            .count()
    });
    hold(server, false);
    found
}

/// A full chest, an item frame and a chest minecart changed right before the call: all are in
/// the undo store, new terrain comes, they come back once and never a second time, also after
/// the chest was emptied and its chunk removed again.
#[test]
fn chosen_chunks_go_with_their_last_state_and_come_back_once() {
    for format in ["anvil", "soulshale"] {
        let (dir, mut server) = start(
            &format!("chosen-{format}"),
            &format!("[storage]\nworld-format = \"{format}\"\n"),
        );
        server.set_pause_when_empty(0);
        let run = new_run(&mut server, EDITOR);
        set_chest(
            &mut server,
            "{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}",
        );
        hold(&mut server, true);
        for summon in [
            "summon minecraft:glow_item_frame 648 101 648 {Facing:1b,Fixed:1b,Item:{id:\"minecraft:map\",count:1}}",
            "summon minecraft:chest_minecart 650 100 650 {NoGravity:1b,Items:[{Slot:0b,id:\"minecraft:emerald\",count:2}]}",
        ] {
            server.run_console_command(summon);
        }
        assert_eq!(entities_there(&mut server), 2, "{format}");
        let chosen = [CHOSEN, ChunkPos::new(60, 60)];
        let (removed, results) = choose(&mut server, &run, &chosen);
        assert_eq!(
            (removed, results),
            (1, vec![trim_keep::NONE, trim_keep::MISSING]),
            "{format}"
        );
        assert_eq!(chest(&mut server), "", "{format}: new terrain");
        assert_eq!(entities_there(&mut server), 0, "{format}");

        // The new chunk goes too, so there is room for the old one.
        let fresh = new_run(&mut server, EDITOR);
        assert_eq!(choose(&mut server, &fresh, &[CHOSEN]).0, 1, "{format}");
        assert_eq!(restore(&mut server, &run), (1, 0), "{format}");
        assert!(chest(&mut server).contains("diamond"), "{format}");
        assert_eq!(entities_there(&mut server), 2, "{format}");
        assert_eq!(restore(&mut server, &run), (0, 0), "{format}");

        set_chest(&mut server, "{Items:[]}");
        let emptied = new_run(&mut server, EDITOR);
        assert_eq!(choose(&mut server, &emptied, &[CHOSEN]).0, 1, "{format}");
        assert_eq!(restore(&mut server, &run), (0, 0), "{format}: once only");
        assert_eq!(restore(&mut server, &emptied), (1, 0), "{format}");
        let last = chest(&mut server);
        assert!(
            last.contains("chest") && !last.contains("diamond"),
            "{last}"
        );
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// A forced chunk and one near a player stay and say why.
#[test]
fn chosen_chunks_in_use_stay() {
    let (dir, mut server) = start("chosen-in-use", "");
    let _inbound = server.join_unread("Near", 1, None, 2);
    server.step_until_held(HOME, 1);
    set_chest(&mut server, "{}");
    on(&mut server, HOME, |w| {
        w.level_mut().set_chunk_forced(CHOSEN, true)
    });
    let near = on(&mut server, HOME, |w| {
        let id = w.entities().player_by_uuid(1).unwrap();
        let pos = w.entities().store.get(id).unwrap().pos();
        let chunk = |v: f64| soulshale_base::math::floor(v) >> 4;
        ChunkPos::new(chunk(pos.x), chunk(pos.z))
    });
    let run = new_run(&mut server, EDITOR);
    let (removed, results) = choose(&mut server, &run, &[near]);
    assert_eq!((removed, results), (0, vec![trim_keep::PLAYER]));
    let (removed, results) = choose(&mut server, &run, &[CHOSEN]);
    assert_eq!((removed, results), (0, vec![trim_keep::LOADED]));
    assert!(chest(&mut server).contains("chest"));

    // A list that says nothing sure about each chunk is refused.
    let services = server.services();
    let home = handle(&services, HOME);
    let refused = |chunks: &[ChunkPos], results: usize| {
        let chunks: Vec<i64> = chunks.iter().map(|c| c.as_long()).collect();
        let mut results = vec![0; results];
        TrimGlobal::remove_chosen(
            &services,
            &Caller::server(),
            home,
            "1",
            &chunks,
            &mut results,
        )
        .map(|_| ())
        .map_err(|e| e.code)
    };
    let other = ChunkPos::new(CHOSEN.x + 1, CHOSEN.z);
    let invalid = Err(status::INVALID_ARGUMENT);
    assert_eq!(refused(&[CHOSEN, CHOSEN], 2), invalid);
    assert_eq!(refused(&[CHOSEN, other], 1), invalid);
    assert_eq!(refused(&[CHOSEN, near], 2), invalid);
    assert_eq!(refused(&[CHOSEN, other], 2), Err(status::NOT_FOUND));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A chest in a chosen chunk is open for a player in another world: the menu closes with the
/// chunk, it has no slots of its own to take from.
#[test]
fn a_menu_over_a_removed_chest_closes() {
    const VIEWER: u128 = 0xc4e5;
    let (dir, mut server) = start("chosen-menu", "");
    let _inbound = server.join_unread("Viewer", VIEWER, None, 2);
    server.step_until_held(HOME, VIEWER);
    let mut nether = to(&server.services(), WorldId(1));
    nether.pos.y = 95.0;
    set_chest(
        &mut server,
        "{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}",
    );
    let identity = on(&mut server, HOME, |w| {
        let at = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
        w.level().block_entity_identity(at).unwrap()
    });
    let spec = MenuTarget {
        size: soulshale_abi::size_of::<MenuTarget>(),
        kind: menu_owner::BLOCK,
        world: handle(&server.services(), HOME),
        entity: Uuid::from_u128(0),
        pos: CHEST,
        other: CHEST,
        first: identity,
        second: 0,
        reachable: 0,
        session: 1,
    };
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.move_player_now(VIEWER, &nether).unwrap();
    worlds
        .open_remote(VIEWER, &spec, "minecraft:generic_9x3", Text::Plain("Chest"))
        .unwrap();
    drop(worlds);
    let open = |server: &mut Server| {
        on(server, WorldId(1), |w| {
            let id = w.entities().player_by_uuid(VIEWER).unwrap();
            w.entities()
                .player(id)
                .unwrap()
                .inventory
                .container
                .is_some()
        })
    };
    assert!(open(&mut server));
    let run = new_run(&mut server, EDITOR);
    let (removed, results) = choose(&mut server, &run, &[CHOSEN]);
    assert_eq!((removed, results), (1, vec![trim_keep::NONE]));
    server.step_once();
    assert!(!open(&mut server), "the menu closes with its chest");
    assert_eq!(restore(&mut server, &run), (1, 0));
    assert!(chest(&mut server).contains("diamond"));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The trim plugin's `/trim confirm` asks for the facts and the trims on the thread that owns the
/// world, while nothing ticks: they come at once.
#[test]
fn the_owner_gets_the_facts_at_once() {
    let (dir, server) = start("chosen-facts", "");
    let since = Instant::now();
    let facts = TrimPorts::world(&**server.frame(), HOME).unwrap();
    assert_eq!(facts.view_distance, 2);
    assert_eq!(
        server.frame().runs(EDITOR, HOME).unwrap(),
        <[&str; 0]>::default()
    );
    assert!(since.elapsed() < std::time::Duration::from_secs(10));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Two plugins with trims in one world: neither sees, reads, deletes or restores the other's,
/// and `run.json` keeps its owner. A trim of an older server, which names none, is everybody's.
#[test]
fn a_trim_belongs_to_the_plugin_that_made_it() {
    let (dir, mut server) = start("chosen-owners", "");
    let editor = new_run(&mut server, EDITOR);
    let trimmer = new_run(&mut server, "trimmer");
    let folder = server
        .frame()
        .operator
        .dir()
        .join(soulshale_storage::trim::DIR);
    let old = soulshale_storage::trim::trash::RunDir::create(&folder, "minecraft:overworld");
    let old = old.unwrap();
    old.write_meta(&serde_json::json!({"format": "anvil"}))
        .unwrap();
    let old = old.id();
    aside(&mut server, move |trim| {
        let not_found = |code: Result<()>| {
            assert_eq!(code.map_err(|e| e.code), Err(status::NOT_FOUND));
        };
        // What `/trim purge` and the trims' age limit go through.
        assert_eq!(trim.runs("trimmer", HOME).unwrap(), [&*trimmer, &*old]);
        assert_eq!(trim.runs(EDITOR, HOME).unwrap(), [&*editor, &*old]);
        let run = &*editor;
        not_found(trim.run_remove("trimmer", HOME, run));
        not_found(trim.run_info("trimmer", HOME, run).map(|_| ()));
        not_found(trim.run_read("trimmer", HOME, run).map(|_| ()));
        not_found(trim.run_write("trimmer", HOME, run, serde_json::json!({})));
        not_found(trim.undo_files("trimmer", HOME, run).map(|_| ()));
        not_found(trim.restore("trimmer", HOME, run, 0).map(|_| ()));
        not_found(
            trim.remove("trimmer", HOME, run, (0, 0), Vec::new(), 0)
                .map(|_| ()),
        );
        not_found(
            trim.remove_chosen("trimmer", HOME, run, (0, 0), &[], &mut [])
                .map(|_| ()),
        );

        let forged = serde_json::json!({"plugin": "trimmer", "state": "done"});
        trim.run_write(EDITOR, HOME, run, forged.clone()).unwrap();
        let json = trim.run_read(EDITOR, HOME, run).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(
            (&json["plugin"], &json["state"]),
            (&EDITOR.into(), &"done".into())
        );
        trim.run_write(EDITOR, HOME, &old, forged).unwrap();
        assert_eq!(trim.runs("another", HOME).unwrap(), [&*old]);
        trim.run_remove("trimmer", HOME, &old).unwrap();
        trim.run_remove(EDITOR, HOME, run).unwrap();
        assert_eq!(trim.runs(EDITOR, HOME).unwrap(), <[&str; 0]>::default());
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A server killed between the undo store and the world has a chunk in both: when it starts
/// again the chunk leaves the undo store before anybody can empty its chests, so removing it
/// once more and undoing the first removal does not bring them back full.
#[test]
fn an_interrupted_removal_is_settled_at_the_start() {
    let toml = "[storage]\nworld-format = \"soulshale\"\n";
    let (dir, mut server) = start("chosen-interrupted", toml);
    let items = "{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}";
    set_chest(&mut server, items);
    let run = new_run(&mut server, EDITOR);
    assert_eq!(choose(&mut server, &run, &[CHOSEN]).0, 1);
    // In the world again, as if the server had not come to the deletion.
    set_chest(&mut server, items);
    let folder = server
        .frame()
        .operator
        .dir()
        .join(soulshale_storage::trim::DIR);
    server.shutdown();
    let runs = soulshale_storage::trim::trash::RunDir::list(
        &folder,
        soulshale_data::names::dimension::OVERWORLD,
    );
    let note = runs[0].path.join("r.1.1.doubt");
    fs::write(&note, "[[40,40]]").unwrap();

    let mut server = start_in(&dir, toml);
    assert!(!note.exists());
    assert!(chest(&mut server).contains("diamond"));
    set_chest(&mut server, "{Items:[]}");
    let second = new_run(&mut server, EDITOR);
    assert_eq!(choose(&mut server, &second, &[CHOSEN]).0, 1);
    assert_eq!(restore(&mut server, &run), (0, 0));
    assert_eq!(restore(&mut server, &second), (1, 0));
    assert!(!chest(&mut server).contains("diamond"));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
