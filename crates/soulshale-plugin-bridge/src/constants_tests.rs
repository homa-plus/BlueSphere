use std::sync::{Mutex, PoisonError};

use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    BlockState, Concurrent, ErrorCode, Key, block_type, item_type, raw, server, server_rule,
};

/// What the plugin read in its `load`.
type Read = (
    server::ServerVersion,
    server::Resources,
    String,
    u32,
    String,
);

static READ: Mutex<Option<Read>> = Mutex::new(None);

struct Reader;

impl ConcurrentPlugin for Reader {
    fn load(_: &mut Load<Self, Concurrent>) -> Result<Self> {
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

/// A plugin reads in `load`, before the server runs, what does not depend on it.
#[test]
fn plugins_read_constants_in_load() {
    let dir = std::env::temp_dir().join(format!("soulshale-constants-{}", std::process::id()));
    let mut config = soulshale_config::Config::peek(&dir).expect("the defaults");
    config.server.plugins.enabled = false;
    let (host, ..) = crate::load(&dir, &config, crate::hosting::VanillaJar::None, || ());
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
}

/// The readings start with the first call and need no tick, so they go on in a paused server.
#[test]
#[cfg(target_os = "linux")]
fn plugins_read_the_memory_and_cpu_use() {
    use soulshale_plugin_host::api::{Caller, ServerGlobal as _};
    let dir = std::env::temp_dir().join("soulshale-no-server-folder");
    let constants =
        super::Constants::new(&soulshale_config::Config::peek(&dir).expect("the defaults"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let read = loop {
        let read = constants.resources(&Caller::server()).unwrap();
        if read.cpu_used >= 0.0 {
            break read;
        }
        assert!(std::time::Instant::now() < deadline, "{read:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(read.memory_used > 1 << 20, "{read:?}");
    assert!(
        read.memory_limit == -1 || read.memory_limit > 1 << 20,
        "{read:?}"
    );
    assert!(read.cpu_cores > 0.0, "{read:?}");
}
