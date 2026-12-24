//! `GROWTH_BLOCKS` with a plugin: it cancels the first use of bone meal in a pool and changes the
//! seagrass of the second one through the lists of the record.

use std::sync::Mutex;

use soulshale_abi::blocks::set_mode;
use soulshale_abi::events::grow_cause;
use soulshale_abi::{BlockPos, face};
use soulshale_plugin::{Command, Ctx, Event as _, Load, Owner, Plugin, event, raw, scheduler};
use soulshale_plugin_host::Switched;

use super::*;

/// The ground in the middle of the pool, one block deep.
const GROUND: BlockPos = BlockPos { x: 8, y: 149, z: 8 };
/// What the event named: the place, the cause, the feature and how many blocks.
static SEEN: Mutex<Vec<(i32, u32, String, usize)>> = Mutex::new(Vec::new());
/// Whether each bone meal was used.
static USED: Mutex<Vec<bool>> = Mutex::new(Vec::new());
/// The blocks of the second use: planned, and what stands there.
static GROWN: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
/// Glass and water.
static STATES: Mutex<[u32; 2]> = Mutex::new([0; 2]);
/// Why the task gave up, while the chunk is still missing.
static FAILED: Mutex<Option<String>> = Mutex::new(None);
static PLANNED: Mutex<Vec<(BlockPos, u32)>> = Mutex::new(Vec::new());

fn state(text: &str) -> soulshale_plugin::Result<u32> {
    raw::blocks::parse_state(text)
}

struct Grower;

impl Plugin for Grower {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        // Nested: the bone meal is the plugin's own call.
        let on = load.on::<event::GrowthBlocks>().nested();
        on.handle(|_, _, e| {
            let mut seen = SEEN.lock().unwrap();
            let count = e.blocks().len();
            seen.push((e.pos().y, e.cause(), e.feature().to_owned(), count));
            if seen.len() == 1 {
                e.cancel();
                return Ok(());
            }
            let blocks = e.blocks().iter().copied();
            *PLANNED.lock().unwrap() = blocks.zip(e.states().iter().copied()).collect();
            let glass = state("minecraft:glass")?;
            // Glass, one that does not exist, left out, as planned, and so on.
            for (i, s) in e.states().iter_mut().enumerate() {
                match i % 4 {
                    0 => *s = glass,
                    1 => *s = u32::MAX,
                    _ => {}
                }
            }
            for keep in e.keep().iter_mut().skip(2).step_by(4) {
                *keep = 0;
            }
            Ok(())
        })?;
        load.command(Command::literal("growgrass").executes(|_, _, _| {
            raw::worlds::list(&mut |w: &WorldHandle| {
                if w.index == 0 {
                    let world = *w;
                    let task = move |ctx: &Ctx<'_>| {
                        *FAILED.lock().unwrap() = grow(ctx, world).err().map(|e| e.to_string());
                        Ok(())
                    };
                    scheduler::run_on(Owner::World(world), 0, task).unwrap();
                }
            })?;
            Ok(1)
        }))?;
        Ok(Self)
    }
}

fn grow(ctx: &Ctx<'_>, world: WorldHandle) -> soulshale_plugin::Result<()> {
    if !SEEN.lock().unwrap().is_empty() {
        return Ok(());
    }
    let (glass, water) = (state("minecraft:glass")?, state("minecraft:water")?);
    *STATES.lock().unwrap() = [glass, water];
    let dirt = state("minecraft:dirt")?;
    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        let edge = [x, z].iter().any(|c| [0, 15].contains(c));
        let floor = BlockPos { x, z, ..GROUND };
        let above = BlockPos { y: 150, ..floor };
        let fill = if edge { dirt } else { water };
        raw::blocks::set(ctx, world, floor, dirt, set_mode::NO_PHYSICS)?;
        raw::blocks::set(ctx, world, above, fill, set_mode::NO_PHYSICS)?;
    }
    for _ in 0..2 {
        let used = raw::blocks::bone_meal(ctx, world, GROUND, face::UP)?;
        USED.lock().unwrap().push(used);
    }
    for (pos, planned) in PLANNED.lock().unwrap().iter() {
        let now = raw::blocks::get(ctx, world, *pos)?;
        GROWN.lock().unwrap().push((*planned, now));
    }
    Ok(())
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Grower>>()
}

#[test]
fn a_plugin_changes_growing_seagrass() {
    if !own_process::is_own(module_path!(), "a_plugin_changes_growing_seagrass") {
        return;
    }
    let (dir, mut server) = start("growth-blocks", "");
    server.step_once();
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"grower\"\nname = \"grower\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"grower\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let mut worlds = lent::LentWorlds::new(&mut server);
    let on = host.enable_linked("grower", &mut worlds);
    assert_eq!(on, Switched::On { pack: false });
    // As the console does it when a plugin is turned on: the events of the worlds reach it.
    soulshale_plugin_host::GlobalWorlds::lend(&mut worlds);
    worlds.attach_plugins();
    drop(worlds);
    drop(std::panic::take_hook());
    server.run_console_command("forceload add -16 -16 31 31");
    let deadline = Instant::now() + Duration::from_secs(20);
    while GROWN.lock().unwrap().is_empty() && Instant::now() < deadline {
        server.step_once();
        if USED.lock().unwrap().is_empty() {
            server.run_console_command("growgrass");
        }
    }
    let seen = SEEN.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{:?} {:?}", FAILED.lock(), USED.lock());
    for (y, cause, feature, blocks) in &seen {
        let named = (*y, *cause, feature.as_str());
        assert_eq!(named, (GROUND.y, grow_cause::PLUGIN, ""));
        assert!(*blocks > 8, "{blocks}");
    }
    assert_eq!(
        *USED.lock().unwrap(),
        [false, true],
        "the first is cancelled"
    );
    let [glass, water] = *STATES.lock().unwrap();
    for (i, (planned, now)) in GROWN.lock().unwrap().iter().enumerate() {
        let expected = match i % 4 {
            0 => glass,
            2 => water,
            _ => *planned,
        };
        assert_ne!(*planned, water, "block {i}");
        assert_eq!(*now, expected, "block {i}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
