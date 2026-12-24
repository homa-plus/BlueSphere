//! A development reload: what a plugin's old build registered in the server is gone when the new
//! one loads, and what the new one registers at once stays. Chunk tickets are taken from every
//! kind of callback.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_abi::structures::PlaceSpec;
use soulshale_abi::{BlockBox, BlockPos, size_of};
use soulshale_plugin::bossbar::{BarColor, BarStyle, BossBar};
use soulshale_plugin::{
    Command, Ctx, FakeEntity, ItemStack, Key, Load, Owner, Plugin, Recipe, TabEntry, World, event,
    raw, scheduler,
};

use super::*;

const PLAYER: u128 = 0x5e11;
const NODE: &str = "shop.vip";
/// The chunk of the old build's ticket and the one both builds take a ticket on, in a task.
const FAR: i32 = 1000;
const BOTH: i32 = 1040;
/// The chunks the old build takes in a command and in an event.
const COMMAND: i32 = 1080;
const EVENT: i32 = 1120;
/// The one it asks for in a command right before it is replaced.
const LATE: i32 = 1160;
/// The one it holds.
const HELD: i32 = 1200;
const CHUNKS: [i32; 6] = [FAR, BOTH, COMMAND, EVENT, LATE, HELD];

/// What the old build got: its handles.
#[derive(Clone, Copy, Debug, Default)]
struct Handles {
    bar: u64,
    board: u64,
    fake: i32,
    template: u64,
    placement: u64,
    draft: u64,
}

static HANDLES: Mutex<Option<Handles>> = Mutex::new(None);
/// What the new build still found, and whether it could add its recipe.
static FOUND: Mutex<Option<(Vec<&'static str>, bool)>> = Mutex::new(None);
/// How far [`CHUNKS`] are loaded.
static STATES: Mutex<[u32; 6]> = Mutex::new([0; 6]);
/// What `set_ticket` of a chunk no world has answered in a command.
static OUTSIDE: Mutex<Option<i32>> = Mutex::new(None);
/// What reading a chunk of the overworld answers in a task of the global owner.
static GLOBAL: Mutex<Option<Result<u32, i32>>> = Mutex::new(None);

fn add_recipe(result: &str) -> soulshale_plugin::Result<bool> {
    Recipe::shapeless("minecraft:from_shop", ItemStack::of(result, 1)?)
        .ingredient("minecraft:dirt")
        .add()
}

fn overworld() -> soulshale_plugin::Result<WorldHandle> {
    let mut found = WorldHandle::NONE;
    raw::worlds::list(&mut |w: &WorldHandle| {
        if w.index == 0 {
            found = *w;
        }
    })?;
    Ok(found)
}

fn ticket(chunk: i32) -> soulshale_plugin::Result<()> {
    let world = overworld()?;
    scheduler::run_on(Owner::World(world), 0, move |ctx| {
        raw::chunks::set_ticket(ctx, world, chunk, chunk, true)
    })?;
    Ok(())
}

/// Looks at [`CHUNKS`] in the world's next tick.
fn look() {
    let world = overworld().unwrap();
    scheduler::run_on(Owner::World(world), 0, move |ctx| {
        let state = |chunk| raw::chunks::state(ctx, world, chunk, chunk).unwrap();
        *STATES.lock().unwrap() = CHUNKS.map(state);
        Ok(())
    })
    .unwrap();
    scheduler::run_on(Owner::Global, 0, move |ctx| {
        let state = raw::chunks::state(ctx, world, BOTH, BOTH);
        *GLOBAL.lock().unwrap() = Some(state.map_err(|e| e.status()));
        Ok(())
    })
    .unwrap();
}

fn at(world: WorldHandle) -> Location {
    Location {
        world,
        pos: Vec3 {
            x: 0.5,
            y: 100.0,
            z: 0.5,
        },
        yaw: 0.0,
        pitch: 0.0,
    }
}

/// Everything the server holds for a plugin.
fn register(ctx: &Ctx<'_>, world: WorldHandle) -> soulshale_plugin::Result<Handles> {
    let player = Uuid::from_u128(PLAYER);
    raw::commands::grant(player, NODE, true, 0)?;
    raw::server::set_pause_allowed(false)?;
    TabEntry::new(Uuid::from_u128(77), "Entry").show_everyone()?;
    let bar = BossBar::new("Shop", 1.0, BarColor::Pink, BarStyle::default())?;
    bar.show(&[player])?;
    let board = raw::client::board_create()?;
    raw::client::board_show(player, board)?;
    let kind = Key::of("minecraft:pig")?;
    let fake = FakeEntity::builder(kind, at(world)).spawn()?.into_id();
    let pos = BlockPos { x: 0, y: -61, z: 0 };
    let area = BlockBox { min: pos, max: pos };
    let template = raw::structures::capture(ctx, world, area, 0)?;
    let placement = raw::structures::place_begin(
        ctx,
        world,
        template,
        &PlaceSpec {
            size: size_of::<PlaceSpec>(),
            pos,
            rotation: 0,
            mirror: 0,
            integrity: 1.0,
            seed: 1,
            flags: 0,
            palette: 0,
        },
    )?;
    let handle = bar.handle();
    // It stays: the drop would remove it.
    std::mem::forget(bar);
    Ok(Handles {
        bar: handle,
        board,
        fake,
        template,
        placement,
        draft: raw::entities::prepare_mob(ctx, world, kind.raw(), at(world).pos)?,
    })
}

/// What of the old build's is still there.
fn left(old: Handles) -> soulshale_plugin::Result<Vec<&'static str>> {
    let player = Uuid::from_u128(PLAYER);
    let found = [
        ("grant", raw::commands::has_permission(player, NODE)?),
        (
            "bar",
            raw::client::bar_show(old.bar, &[player], true).is_ok(),
        ),
        ("board", raw::client::board_release(old.board).is_ok()),
        ("fake entity", raw::client::fake_remove(old.fake).is_ok()),
        (
            "tab entry",
            raw::client::tab_remove(Uuid::from_u128(77), &[]).is_ok(),
        ),
        (
            "placement",
            raw::structures::place_release(old.placement).is_ok(),
        ),
        ("template", raw::structures::info(old.template).is_ok()),
        (
            "prepared mob",
            raw::entities::discard_prepared(old.draft).is_ok(),
        ),
    ];
    Ok(found.into_iter().filter(|f| f.1).map(|f| f.0).collect())
}

/// Both builds: the SDK keeps one plugin type per process.
struct Shop;

/// Whether the new build runs.
static NEW: AtomicBool = AtomicBool::new(false);

impl Plugin for Shop {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        for (name, chunk) in [("shopticket", COMMAND), ("shoplate", LATE)] {
            load.command(Command::literal(name).executes(move |_, ctx, _| {
                let world = overworld()?;
                raw::chunks::set_ticket(ctx, world, chunk, chunk, true)?;
                let outside = raw::chunks::set_ticket(ctx, world, i32::MAX, 0, true);
                *OUTSIDE.lock().unwrap() = outside.err().map(|e| e.status());
                Ok(1)
            }))?;
        }
        load.on::<event::EntitySpawn>().handle(|_, ctx, _| {
            if !NEW.load(Ordering::Relaxed) {
                raw::chunks::set_ticket(ctx, overworld()?, EVENT, EVENT, true)?;
            }
            Ok(())
        })?;
        Ok(Self)
    }

    fn enable(&mut self, ctx: &Ctx<'_>) -> soulshale_plugin::Result<()> {
        if NEW.load(Ordering::Relaxed) {
            let old = HANDLES.lock().unwrap().expect("the old build ran");
            *FOUND.lock().unwrap() = Some((left(old)?, add_recipe("minecraft:emerald")?));
            return ticket(BOTH);
        }
        assert!(add_recipe("minecraft:diamond")?);
        ticket(FAR)?;
        ticket(BOTH)?;
        let world = overworld()?;
        // It reaches the worlds its thread has.
        raw::chunks::state(ctx, world, BOTH, BOTH)?;
        // Never dropped, as when a build stops in the middle of an edit.
        std::mem::forget(World(world).hold_chunk(HELD, HELD, true, |_| Ok(()))?);
        scheduler::run_on(Owner::World(world), 0, move |ctx| {
            *HANDLES.lock().unwrap() = Some(register(ctx, world).unwrap());
            Ok(())
        })?;
        Ok(())
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Shop>>()
}

fn step_until(server: &mut Server, what: &str, done: impl Fn([u32; 6]) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        look();
        server.step_once();
        let states = *STATES.lock().unwrap();
        if done(states) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {states:?}");
    }
}

#[test]
fn a_new_build_finds_nothing_of_the_old_one() {
    if !own_process::is_own(module_path!(), "a_new_build_finds_nothing_of_the_old_one") {
        return;
    }
    let (dir, mut server) = start("plugin-builds", "");
    let _inbound = server.join_unread("Customer", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"shop\"\nname = \"shop\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"shop\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("shop", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    server.step_once();
    server.run_console_command("shopticket");
    server.run_console_command("summon minecraft:pig 0 100 0");
    step_until(&mut server, "every ticket loads", |states| {
        states == [3, 3, 3, 3, 0, 1]
    });
    assert_eq!(*OUTSIDE.lock().unwrap(), Some(status::INVALID_ARGUMENT));
    assert!(
        matches!(*GLOBAL.lock().unwrap(), Some(Ok(_))),
        "a global task reaches a world"
    );
    let handles = HANDLES.lock().unwrap().expect("everything is registered");
    assert_ne!(handles.draft, 0);
    let pause_allowed = |server: &Server| server.global.parts().ticking.tick_rate().pause_allowed();
    assert!(!pause_allowed(&server));
    assert!(host.has_permission(PLAYER, NODE, false));

    // Queued: the old build is gone when the world takes it.
    server.run_console_command("shoplate");
    NEW.store(true, Ordering::Relaxed);
    host.reload_linked("shop", entry)
        .expect("the new build runs");
    drop(std::panic::take_hook());
    let found = FOUND.lock().unwrap().take();
    assert_eq!(found, Some((Vec::new(), true)));
    assert!(pause_allowed(&server));
    let recipes = server.global.systems.packs.plugin_recipes.snapshot();
    assert_eq!(recipes.len(), 1);
    assert!(recipes[0].1.to_string().contains("emerald"), "{recipes:?}");
    step_until(&mut server, "only the new ticket stays", |states| {
        states == [0, 3, 0, 0, 0, 0]
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
