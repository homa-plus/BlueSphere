//! The first plugin of a server that started without one: turned on, it gets every loaded world as
//! if it had run at the start.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

use soulshale_plugin::{Command, Load, Plugin, event, raw};
use soulshale_plugin_host::Switched;

use super::*;

/// The worlds (one bit each) whose spawn events arrived.
static SPAWNS: AtomicU32 = AtomicU32::new(0);
/// The worlds (one bit each) that took the ticket of a command.
static TICKETS: AtomicU32 = AtomicU32::new(0);
const WORLDS: u32 = 0b111;

struct Late;

impl Plugin for Late {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.command(Command::literal("lateticket").executes(|_, ctx, _| {
            raw::worlds::list(&mut |w: &WorldHandle| {
                if raw::chunks::set_ticket(ctx, *w, 1000, 1000, true).is_ok() {
                    TICKETS.fetch_or(1 << w.index, Ordering::Relaxed);
                }
            })?;
            Ok(1)
        }))?;
        load.on::<event::EntitySpawn>().handle(|_, _, e| {
            SPAWNS.fetch_or(1 << e.at().world.index, Ordering::Relaxed);
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Late>>()
}

fn turned_on_gets_every_world(name: &str, toml: &str) {
    let (dir, mut server) = start(name, toml);
    server.step_once();
    let host = server.global.plugin.plugins.clone();
    let slot = |server: &Server, id| crate::plugins::world_slot(&server.global, id);
    assert!(slot(&server, WorldId(0)).is_none(), "no plugin, no cost");
    let manifest =
        "id = \"late\"\nname = \"late\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"late\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("late", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, Switched::On { pack: false });
    for id in [0, 1, 2].map(WorldId) {
        assert!(slot(&server, id).is_some(), "world {id:?} has the plugin");
    }
    drop(std::panic::take_hook());
    server.step_once();

    server.run_console_command("lateticket");
    for world in ["overworld", "the_nether", "the_end"] {
        server.run_console_command(&format!(
            "execute in minecraft:{world} run summon minecraft:armor_stand 0 100 0"
        ));
    }
    let deadline = Instant::now() + WAIT;
    let seen = || {
        (
            SPAWNS.load(Ordering::Relaxed),
            TICKETS.load(Ordering::Relaxed),
        )
    };
    while seen() != (WORLDS, WORLDS) && Instant::now() < deadline {
        server.step_once();
    }
    assert_eq!(seen(), (WORLDS, WORLDS), "spawn events and tickets");

    // The owner of a world never waits for itself.
    let (answer, refused) = mpsc::channel();
    let slot = slot(&server, WorldId(0)).expect("the overworld has its slot");
    server.handle().run_in_world(WorldId(0), move |_| {
        let _ = answer.send(slot.handover.call(true, |_, _| ()).is_err());
    });
    let deadline = Instant::now() + WAIT;
    let mut answered = None;
    while answered.is_none() && Instant::now() < deadline {
        server.step_once();
        answered = refused.try_recv().ok();
    }
    assert_eq!(answered, Some(true));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_plugin_turned_on_later_gets_every_world() {
    if !own_process::is_own(module_path!(), "a_plugin_turned_on_later_gets_every_world") {
        return;
    }
    turned_on_gets_every_world("late-sequential", "");
}

#[test]
fn a_plugin_turned_on_later_gets_every_parallel_world() {
    if !own_process::is_own(
        module_path!(),
        "a_plugin_turned_on_later_gets_every_parallel_world",
    ) {
        return;
    }
    let toml = "[performance.tick]\nparallel-dimensions = true\n";
    turned_on_gets_every_world("late-parallel", toml);
}
