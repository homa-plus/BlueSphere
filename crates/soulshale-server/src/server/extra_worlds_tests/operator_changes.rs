//! `PERMISSIONS_CHANGED` for a changed operator level: once for each change, whichever way it
//! happened, and none when nothing changed.

use soulshale_abi::events::permission_change;
use soulshale_plugin::slots::{self, Permission};
use soulshale_plugin::{Load, OfflinePlayer, Plugin, event, permissions_changed};

use super::*;

/// The players the event fired for since the last look, with node, change and whether the
/// player is an operator for the handler.
static CHANGED: Mutex<Vec<(u128, String, u32, bool)>> = Mutex::new(Vec::new());

struct Remembers;

impl Plugin for Remembers {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        slots::permission_provider(|_, _| Permission::Undefined)?;
        load.on::<event::PermissionsChanged>().handle(|_, _, e| {
            let operator = OfflinePlayer::of(e.player()).is_op()?;
            let seen = (
                e.player().to_u128(),
                e.node().to_owned(),
                e.change(),
                operator,
            );
            CHANGED.lock().unwrap().push(seen);
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Remembers>>()
}

const ALICE: u128 = 1;

fn write_ops(dir: &std::path::Path, level: Option<u8>) {
    let entry = level.map(|level| {
        let uuid = format!("00000000-0000-0000-0000-{ALICE:012x}");
        serde_json::json!({"uuid": uuid, "name": "Alice", "level": level})
    });
    let ops = serde_json::Value::from(Vec::from_iter(entry));
    fs::write(dir.join("ops.json"), ops.to_string()).unwrap();
}

fn rcon(server: &mut Server, line: &str) {
    server.run_remote_command(
        line.to_owned(),
        crate::commands::RconOutput::new("127.0.0.1:25575".to_owned(), 0),
        Box::new(|_| {}),
    );
}

/// As the control socket's `run` (the console window and hosting panels).
fn control(server: &mut Server, line: &str) {
    let out = crate::commands::RconOutput::control(4, false, 1);
    server.run_remote_command(line.to_owned(), out, Box::new(|_| {}));
}

#[test]
fn every_operator_change_is_announced_once() {
    if !own_process::is_own(module_path!(), "every_operator_change_is_announced_once") {
        return;
    }
    let (dir, mut server) = start("operator-changes", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"remembers\"\nname = \"remembers\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"remembers\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.reload_linked("remembers", entry)
        .expect("the plugin runs");
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    let mut inbound = Vec::new();
    for (name, uuid) in [("Alice", ALICE), ("Bob", 2)] {
        inbound.push(server.join_unread(name, uuid, None, 2));
        server.step_until_held(WorldId(0), uuid);
    }
    let check = |server: &mut Server, way: &str, operator: Option<bool>| {
        for _ in 0..3 {
            server.step_once();
        }
        let event = |op| (ALICE, String::new(), permission_change::ANNOUNCED, op);
        let expected = Vec::from_iter(operator.map(event));
        assert_eq!(
            std::mem::take(&mut *CHANGED.lock().unwrap()),
            expected,
            "{way}"
        );
    };
    check(&mut server, "nothing happened", None);

    server.run_console_command("op Alice");
    check(&mut server, "console op", Some(true));
    server.run_console_command("op Alice");
    check(&mut server, "op of an operator", None);
    server.run_console_command("execute as Alice run deop Alice");
    check(&mut server, "deop as a player", Some(false));
    server.run_console_command("deop Alice");
    check(&mut server, "deop of no operator", None);

    rcon(&mut server, "op Alice");
    check(&mut server, "RCON op", Some(true));
    rcon(&mut server, "deop Alice");
    check(&mut server, "RCON deop", Some(false));
    control(&mut server, "op Alice");
    check(&mut server, "control socket op", Some(true));
    control(&mut server, "deop Alice");
    check(&mut server, "control socket deop", Some(false));

    let alice = OfflinePlayer::of(Uuid::from_u128(ALICE));
    alice.set_op(true).unwrap();
    check(&mut server, "plugin op", Some(true));
    alice.set_op(true).unwrap();
    check(&mut server, "plugin op of an operator", None);
    alice.set_op(false).unwrap();
    // The provider announces the same change: still one event.
    permissions_changed(Some(Uuid::from_u128(ALICE))).unwrap();
    check(&mut server, "plugin deop with the provider", Some(false));

    for (level, operator) in [
        (Some(4), Some(true)),
        (Some(2), Some(true)),
        (Some(2), None),
        (None, Some(false)),
    ] {
        write_ops(&dir, level);
        server.run_console_command("whitelist reload");
        check(&mut server, &format!("ops.json with {level:?}"), operator);
    }

    server.global.roster.access.set_proxy_admin(ALICE, true);
    check(&mut server, "an admin of the proxy", Some(true));
    server.global.roster.access.set_proxy_admin(ALICE, false);
    check(&mut server, "no admin of the proxy", Some(false));

    OfflinePlayer::of(Uuid::from_u128(99)).set_op(true).unwrap();
    check(&mut server, "an offline player", None);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
