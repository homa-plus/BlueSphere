//! What the permission provider announces (`commands.permissions_changed`): one event and one
//! command tree for each player concerned, however often it is announced in a tick.

use soulshale_abi::events::permission_change;
use soulshale_game::player::PacketSink;
use soulshale_plugin::slots::{self, Permission};
use soulshale_plugin::{Load, Plugin, event, permissions_changed};
use soulshale_protocol::packets::play::clientbound::Commands;
use soulshale_protocol::{Packet as _, SharedPacket};

use super::*;

/// More than get their command tree in one tick.
const PLAYERS: usize = 10;

/// The players `PERMISSIONS_CHANGED` fired for since the last look, with node and change.
static CHANGED: Mutex<Vec<(u128, String, u32)>> = Mutex::new(Vec::new());

struct Ranks;

impl Plugin for Ranks {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        slots::permission_provider(|_, _| Permission::Undefined)?;
        load.on::<event::PermissionsChanged>().handle(|_, _, e| {
            let seen = (e.player().to_u128(), e.node().to_owned(), e.change());
            CHANGED.lock().unwrap().push(seen);
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Ranks>>()
}

/// Counts the command trees a player gets.
#[derive(Default)]
struct Trees(Mutex<usize>);

impl PacketSink for Trees {
    fn send_body(&self, body: Vec<u8>) -> bool {
        if soulshale_protocol::tap::packet_id(&body) == Some(Commands::ID) {
            *self.0.lock().unwrap() += 1;
        }
        true
    }
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

#[test]
fn announced_permissions_reach_each_player_once() {
    if !own_process::is_own(
        module_path!(),
        "announced_permissions_reach_each_player_once",
    ) {
        return;
    }
    let (dir, mut server) = start("permission-provider", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"ranks\"\nname = \"ranks\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"ranks\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    // Loaded while the server runs, it waits to be turned on: a reload starts it.
    host.reload_linked("ranks", entry).expect("the plugin runs");
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    let sinks: Vec<Arc<Trees>> = std::iter::repeat_with(Arc::default).take(PLAYERS).collect();
    let mut inbound = Vec::new();
    for (uuid, sink) in (1..).zip(&sinks) {
        inbound.push(server.join_unread(&format!("P{uuid}"), uuid, Some(sink.clone()), 2));
        server.step_until_held(WorldId(0), uuid);
    }
    for _ in 0..3 {
        server.step_once();
    }
    // What came since the last look: the events and the trees of each player.
    let look = || {
        let trees = sinks
            .iter()
            .map(|s| std::mem::take(&mut *s.0.lock().unwrap()));
        let trees: Vec<usize> = trees.collect();
        (std::mem::take(&mut *CHANGED.lock().unwrap()), trees)
    };
    look();
    let announced = |uuid| (uuid, String::new(), permission_change::ANNOUNCED);

    let second = Some(Uuid::from_u128(2));
    for _ in 0..3 {
        permissions_changed(second).unwrap();
    }
    permissions_changed(Some(Uuid::from_u128(99))).expect("an offline player is no error");
    for _ in 0..3 {
        server.step_once();
    }
    let mut one = vec![0; PLAYERS];
    one[1] = 1;
    assert_eq!(look(), (vec![announced(2)], one));

    for _ in 0..3 {
        permissions_changed(None).unwrap();
        permissions_changed(second).unwrap();
    }
    server.step_once();
    let (mut events, mut trees) = look();
    events.sort_unstable();
    assert_eq!(events, (1..=10).map(announced).collect::<Vec<_>>());
    let first: usize = trees.iter().sum();
    assert!(first < PLAYERS, "everybody's trees at once: {trees:?}");
    for _ in 0..3 {
        server.step_once();
    }
    let (events, rest) = look();
    assert!(events.is_empty(), "{events:?}");
    trees.iter_mut().zip(rest).for_each(|(t, r)| *t += r);
    assert_eq!(trees, vec![1; PLAYERS]);

    // As the Java layer does: its plugins send the trees themselves.
    soulshale_plugin::raw::commands::permissions_changed(second.as_ref(), false).unwrap();
    for _ in 0..3 {
        server.step_once();
    }
    assert_eq!(look(), (vec![announced(2)], vec![0; PLAYERS]));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
