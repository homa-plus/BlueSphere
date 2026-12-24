//! What a plugin reads in its `load`, before the server runs. The SDK connects one plugin per
//! process, so each plugin linked into a test has a test binary of its own.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a test: a failed step fails it"
)]

use std::sync::{Mutex, PoisonError};

use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    BlockState, Concurrent, ErrorCode, Key, block_type, item_type, raw, server, server_rule,
};
use soulshale_plugin_bridge::VanillaJar;

/// What the plugin read in its `load`.
type Read = (
    server::ServerVersion,
    server::Resources,
    String,
    u32,
    String,
);

static READ: Mutex<Option<Read>> = Mutex::new(None);
/// The blocks the plugin's handler was told are placed.
static PLACED: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Reader;

impl ConcurrentPlugin for Reader {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let log = BlockState::parse("oak_log[axis=x]")?;
        raw::data::block_state_info(log.0)?;
        raw::data::entity_type(Key::of("minecraft:pig")?.raw())?;
        raw::data::attribute(Key::of("minecraft:max_health")?.raw())?;
        block_type(log.kind()?)?;
        let read = (
            server::version()?,
            server::resources()?,
            log.text()?,
            item_type(Key::of("minecraft:ender_pearl")?)?.max_stack_size,
            server_rule("plugins.enabled")?,
        );
        *READ.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        load.on::<event::BlockPlace>().handle(|_, _, e| {
            let state = BlockState(e.state()).text()?;
            PLACED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(state);
            Ok(())
        })?;
        // What needs the running server still says so.
        match server::motd() {
            Err(e) if e.code() == ErrorCode::WrongPhase => Ok(Self),
            other => panic!("the server does not run yet: {other:?}"),
        }
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Reader>>()
}

/// A plugin reads in `load`, before the server runs, what does not depend on it, and the events
/// tell it the state of a block the server gives as text.
#[test]
fn plugins_and_events_read_constants() {
    let dir = std::env::temp_dir().join(format!("soulshale-constants-{}", std::process::id()));
    let mut config = soulshale_config::Config::peek(&dir).expect("the defaults");
    config.server.plugins.enabled = false;
    let (host, ..) = soulshale_plugin_bridge::load(&dir, &config, VanillaJar::None, || ());
    let manifest = "id = \"reader\"\nname = \"reader\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"reader\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("load reads them");
    let (version, _, log, pearls, enabled) = READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .expect("the plugin loaded");
    assert_eq!(version.game, soulshale_data::version::VERSION_ID);
    assert_eq!(version.protocol, soulshale_data::version::PROTOCOL_VERSION);
    assert_eq!(version.software_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(log, "minecraft:oak_log[axis=x]");
    assert_eq!(pearls, 16);
    assert_eq!(enabled, "false");
    host.enable_all(&mut soulshale_plugin_host::NoWorlds);
    let facts = soulshale_plugin_host::PlaceFacts {
        against: [1, 63, 2],
        hand: 0,
        item: "",
    };
    let pos = [1, 64, 2];
    assert!(host.block_change(None, Some(&facts), 0, 7, pos, "minecraft:stone"));
    assert_eq!(*PLACED.lock().expect("heard"), ["minecraft:stone"]);
}
