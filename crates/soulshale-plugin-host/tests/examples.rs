//! Builds the example plugins (`examples/*`), the C example (when a C compiler is there)
//! and the conformance plugin as real libraries and loads them all into one host: every
//! example registers its handlers, commands, permissions, providers and services through the
//! C ABI, its commands reach the Brigadier tree, and `enable` runs. The conformance plugin
//! calls every function of every interface with empty arguments; each must answer a known
//! status without crashing the host, and a handler it adds after `load` gets its event.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test: a failed step fails it"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

#[path = "examples/translations.rs"]
mod translations;
#[path = "examples/trim.rs"]
mod trim;

use soulshale_abi::events::respawn_reason;

use soulshale_plugin_host::{
    Arg, ArgValue, ConfiguringPlayer, EventWorlds, Location, NewText, NoWorlds, OfferedPack,
    PacketInterest, PacketProtocol, PluginHost, Protocol, RespawnPlace, Sender, Settings, loader,
};

/// A protocol with a few play packets, for the packet listeners of the examples.
struct TestProtocol;

impl PacketProtocol for TestProtocol {
    fn version(&self) -> i32 {
        0
    }

    fn names(&self, _state: u32, _direction: u32) -> &'static [&'static str] {
        &["minecraft:ping", "minecraft:pong", "minecraft:chat"]
    }

    fn interest(&self, _wanted: &[PacketInterest]) {}
}

/// The Rust examples: (folder, package, library).
const EXAMPLES: [&str; 12] = [
    "hello",
    "commands",
    "protect",
    "shop-menu",
    "world-edit",
    "npc",
    "generator",
    "packets",
    "anticheat",
    "service",
    "shop-api",
    "shop-client",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn target() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root().join("target"), PathBuf::from)
        .join("plugin-tests")
}

/// Where cargo puts the libraries it builds there: below the target's name when one is set for
/// every cargo (the sanitizer run of the nightly does).
fn built() -> PathBuf {
    match std::env::var_os("CARGO_BUILD_TARGET") {
        Some(triple) => target().join(triple).join("debug"),
        None => target().join("debug"),
    }
}

/// Builds packages in their own target directory (the outer cargo holds the workspace's).
fn build(packages: &[String]) {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .current_dir(root())
        .args(["build", "-q", "--target-dir"]);
    command.arg(target());
    for p in packages {
        command.args(["-p", p]);
    }
    assert!(
        command.status().expect("run cargo").success(),
        "building the plugins failed"
    );
}

fn build_external(name: &str) -> PathBuf {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let source = Command::new(python)
        .current_dir(root())
        .args(["scripts/plugin-source.py", name])
        .output()
        .expect("resolve plugin source");
    assert!(
        source.status.success(),
        "{}",
        String::from_utf8_lossy(&source.stderr)
    );
    let folder = PathBuf::from(String::from_utf8(source.stdout).unwrap().trim());
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    assert!(
        Command::new(cargo)
            .current_dir(root())
            .args(["build", "-q", "--locked", "--manifest-path"])
            .arg(folder.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(target())
            .status()
            .expect("run cargo")
            .success(),
        "building {name} failed"
    );
    folder
}

/// Copies a built library with its `plugin.toml` (and `config.toml`) into `plugins/<id>/`.
fn install(plugins: &Path, folder: &Path, library: &Path) -> String {
    let manifest = std::fs::read_to_string(folder.join("plugin.toml")).unwrap();
    let id = manifest
        .lines()
        .find_map(|l| l.strip_prefix("id = "))
        .unwrap()
        .trim_matches('"')
        .to_owned();
    let package = plugins.join(&id);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("plugin.toml"), manifest).unwrap();
    if let Ok(config) = std::fs::read_to_string(folder.join("config.toml")) {
        std::fs::write(package.join("config.toml"), config).unwrap();
    }
    if let Ok(files) = std::fs::read_dir(folder.join("lang")) {
        std::fs::create_dir_all(package.join("lang")).unwrap();
        for file in files.flatten() {
            std::fs::copy(file.path(), package.join("lang").join(file.file_name())).unwrap();
        }
    }
    std::fs::copy(library, package.join(library.file_name().unwrap())).unwrap();
    id
}

fn library_name(folder: &Path) -> String {
    let manifest = std::fs::read_to_string(folder.join("plugin.toml")).unwrap();
    manifest
        .lines()
        .find_map(|l| l.strip_prefix("library = "))
        .unwrap()
        .trim_matches('"')
        .to_owned()
}

/// Builds the C example with the system's C compiler; `None` without one.
fn build_c(out: &Path) -> Option<PathBuf> {
    let folder = root().join("examples/c-plugin");
    let library = out.join(loader::library_file("hello_c"));
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-O1", "-I"])
        .arg(root().join("crates/soulshale-abi/include"))
        .arg(format!("-DSOUL_TARGET=\"{}\"", loader::TARGET))
        .arg("-o")
        .arg(&library)
        .arg(folder.join("hello.c"))
        .status()
        .ok()?;
    status.success().then_some(library)
}

/// A bundled plugin lets an empty server sleep (`performance.sleep`): it declares `sleep-safe`
/// and holds nothing awake while it idles.
fn assert_sleep_safe(host: &PluginHost) {
    assert_eq!(
        host.plugins_keeping_awake(),
        Vec::<String>::new(),
        "the plugin is sleep-safe"
    );
    assert!(
        !host.holds_awake(),
        "the idle plugin holds the server awake"
    );
}

/// The conformance plugin moves a respawn (events 1.45): up, not at all, into a world that is gone.
fn respawns_move(host: &PluginHost) {
    let place = |reason| RespawnPlace {
        reason,
        bed: true,
        anchor: false,
        missing: false,
        location: Location {
            world: 0,
            pos: [1.5, 64.0, -2.5],
            yaw: 90.0,
            pitch: 0.0,
        },
    };
    let chosen = |reason| {
        host.respawn_location(None, 7, &place(reason))
            .map(|to| (to.world, to.pos))
    };
    assert_eq!(chosen(respawn_reason::DEATH), Some((0, [1.5, 65.0, -2.5])));
    assert_eq!(chosen(respawn_reason::END_PORTAL), None);
    assert_eq!(
        chosen(respawn_reason::PLUGIN),
        Some((u32::MAX, [1.5, 64.0, -2.5]))
    );
}

/// The `protect` example takes the blocks inside its region (up to x 16) out of a growing tree.
fn trees_stop_at_a_border(host: &PluginHost) {
    let at = |x| soulshale_abi::BlockPos { x, y: 70, z: 0 };
    let mut planned = soulshale_plugin_host::PlannedBlocks {
        blocks: vec![at(16), at(17), at(18)],
        states: vec![10, 11, 12],
        keep: vec![1; 3],
    };
    let mut e = soulshale_plugin_host::GameEvent {
        kind: soulshale_abi::events::event::GROWTH_BLOCKS,
        blocks: Some(&mut planned),
        ..Default::default()
    };
    host.game_event(None, &mut e);
    assert!(!e.cancelled);
    assert_eq!(planned.states, [10, 11, 12]);
    assert_eq!(planned.keep, [0, 1, 1]);
}

/// What the plugins of this test binary log.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct KeepLog;

impl log::Log for KeepLog {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        LOG.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

fn logged(text: &str) -> bool {
    LOG.lock().unwrap().iter().any(|line| line.contains(text))
}

/// `shop-client` calls the functions of `shop-api`: at once, with a change, and
/// with a later answer. A change by somebody else tells it with an event.
fn plugins_call_each_other(host: &PluginHost) {
    let run = |name: &str, args: &[(&str, ArgValue)]| {
        let trees = host.command_trees();
        let tree = trees.iter().find(|t| t.root.name == name).expect(name);
        let mut node = &tree.root;
        let args: Vec<Arg> = args
            .iter()
            .map(|(name, value)| {
                node = node.children.iter().find(|n| n.name == *name).expect(name);
                Arg {
                    name: (*name).to_owned(),
                    value: value.clone(),
                }
            })
            .collect();
        let command = node.executes.expect("it can be run");
        host.execute_command(command, &Sender::default(), name, &args, None)
    };
    let item = |item: &str| ("item", ArgValue::Text(item.to_owned()));
    assert_eq!(run("price", &[item("diamond")]), Some(1));
    assert_eq!(run("price", &[item("gold")]), Some(0), "no price yet");
    let set = [item("gold"), ("price", ArgValue::Double(3.5))];
    assert_eq!(run("price", &set), Some(1));
    assert_eq!(run("price", &[item("gold")]), Some(1));
    let set = [item("coal"), ("price", ArgValue::Double(0.5))];
    assert_eq!(run("setprice", &set), Some(1));
    assert!(logged("coal costs 0.5 now"), "the event arrives");
    assert_eq!(run("pricelog", &[]), Some(1));
    let line = "gold: 3.5, set by shop-client";
    assert!(!logged(line), "the answer comes later");
    for tick in 1..=3 {
        host.run_global_tasks(tick, &mut NoWorlds);
    }
    assert!(logged(line), "the answer came: {:?}", LOG.lock().unwrap());
}

#[test]
fn examples_and_conformance_load_through_the_abi() {
    let mut packages: Vec<String> = EXAMPLES
        .iter()
        .map(|e| format!("soulshale-example-{e}"))
        .collect();
    packages.push("soulshale-conformance".to_owned());
    build(&packages);
    let dir =
        std::env::temp_dir().join(format!("soulshale-plugin-examples-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins = dir.join("plugins");
    let mut ids = Vec::new();
    for example in EXAMPLES {
        let folder = root().join("examples").join(example);
        let library = built().join(loader::library_file(&library_name(&folder)));
        ids.push(install(&plugins, &folder, &library));
    }
    let conformance = root().join("crates/soulshale-plugin-host/tests/plugins/conformance");
    let library = built().join(loader::library_file(&library_name(&conformance)));
    ids.push(install(&plugins, &conformance, &library));
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(library) = build_c(&dir) {
        ids.push(install(
            &plugins,
            &root().join("examples/c-plugin"),
            &library,
        ));
    }
    let results = dir.join("conformance.txt");
    let _ = log::set_logger(&KeepLog);
    log::set_max_level(log::LevelFilter::Info);
    // SAFETY: no other thread of this test binary reads or writes the environment.
    unsafe { std::env::set_var("SOULSHALE_CONFORMANCE_OUT", &results) };

    let host = PluginHost::load(
        &plugins,
        Settings {
            enabled: true,
            skip_crashed: false,
            required: Vec::new(),
            development: false,
            pins: String::new(),
            skip: Vec::new(),
            data_version: 1,
            server_jar: None,
            packet_protocol: Some(Protocol(std::sync::Arc::new(TestProtocol))),
            ..Settings::default()
        },
    );
    let mut loaded = host.plugins();
    loaded.sort();
    ids.sort();
    assert_eq!(loaded, ids, "every plugin loads");

    let trees = host.command_trees();
    for command in [
        "hello",
        "warp",
        "shop",
        "fill",
        "copy",
        "paste",
        "guard",
        "packetstats",
    ] {
        assert!(
            trees.iter().any(|t| t.root.name == command),
            "/{command} is in the tree"
        );
    }
    host.enable_all(&mut NoWorlds);
    // Plugins that do not declare `sleep-safe` keep an empty server awake (`performance.sleep`).
    assert!(
        host.plugins_keeping_awake()
            .iter()
            .any(|p| p == "conformance"),
        "the conformance plugin keeps the server awake"
    );

    // A handler the conformance plugin added in `enable` (events 1.14) gets the event.
    host.player_chat(EventWorlds::Own(None), 1, "Alex", "hi", &[1]);

    // The resource pack it offers a client in configuration (events 1.44).
    let packs = host.player_configure(&ConfiguringPlayer {
        player: 7,
        name: "Alex",
        address: "127.0.0.1",
        hostname: "localhost:25565",
        locale: "en_us",
        protocol: 770,
        connection: 1,
    });
    assert_eq!(
        packs,
        [OfferedPack {
            id: 7,
            url: "https://example.com/pack.zip".into(),
            hash: "0123456789abcdef0123456789abcdef01234567".into(),
            required: true,
            prompt: Some(NewText::Plain("Please".into())),
        }]
    );

    respawns_move(&host);
    trees_stop_at_a_border(&host);
    plugins_call_each_other(&host);

    let results = std::fs::read_to_string(&results).expect("the conformance plugin ran");
    for line in ["late events.subscribe 0", "late events.handler 0"] {
        assert!(
            results.lines().any(|l| l == line),
            "{line}: late subscription"
        );
    }
    // Refused registrations leave their data to the plugin: the host never calls its `drop`.
    for name in [
        "events.subscribe",
        "network.subscribe",
        "network.subscribe_transactions",
        "scheduler.schedule",
        "chunks.request",
        "ai.add_goal",
        "ai.add_context_goal",
        "data.modify_registry",
        "worldgen.transform",
    ] {
        let prefix = format!("refused {name} ");
        let line = results.lines().find(|l| l.starts_with(&prefix));
        assert!(
            line.is_some_and(|l| l != format!("{prefix}0")),
            "{name}: refused ({line:?})"
        );
    }
    assert!(
        results.lines().any(|l| l == "refused host-drops 0"),
        "the host dropped the data of a refused registration"
    );
    let mut calls = 0;
    for line in results.lines() {
        let mut parts = line.rsplitn(2, ' ');
        let status: i32 = parts.next().unwrap().parse().unwrap();
        assert!(
            (0..=12).contains(&status),
            "{line}: not a status of the ABI"
        );
        calls += 1;
    }
    assert!(
        calls > 2 * 200,
        "both phases call every function ({calls} calls)"
    );
    let report = std::fs::read_to_string(dir.join("conformance-report.txt"))
        .expect("the conformance plugin wrote its report");
    assert!(
        report.lines().any(|l| l.starts_with("soulshale.players")),
        "the report lists the interfaces:\n{report}"
    );
    host.disable_all(&mut NoWorlds);
}

/// The voice chat plugin (`soulshale-voice`) loads through the ABI, starts its voice
/// chat and handles voice plugin messages without a single plugin intervention: servers whose
/// sessions are recorded for replays run it.
#[test]
fn voice_plugin_runs_without_interventions() {
    let folder = build_external("voice");
    let dir = std::env::temp_dir().join(format!("soulshale-plugin-voice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins = dir.join("plugins");
    let library = built().join(loader::library_file(&library_name(&folder)));
    let id = install(&plugins, &folder, &library);
    // Any free port on the loopback address, not the default one of a real server.
    std::fs::write(
        plugins.join(&id).join("config.toml"),
        "port = 0\nbind-address = \"127.0.0.1\"\n",
    )
    .unwrap();
    let host = PluginHost::load(
        &plugins,
        Settings {
            enabled: true,
            skip_crashed: false,
            required: Vec::new(),
            data_version: 1,
            ..Settings::default()
        },
    );
    assert_eq!(host.plugins(), [id]);
    assert!(host.command_trees().iter().any(|t| t.root.name == "voice"));
    host.enable_all(&mut NoWorlds);
    assert_sleep_safe(&host);
    assert!(host.wants_channel("voicechat:request_secret"));
    host.plugin_message(
        EventWorlds::Own(None),
        1,
        "voicechat:request_secret",
        &20i32.to_be_bytes(),
    );
    host.plugin_message(EventWorlds::Own(None), 1, "voicechat:update_state", &[1]);
    host.disable_all(&mut NoWorlds);
    assert_eq!(host.interventions(), 0, "the voice chat intervened");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The tab-list numbers plugin (`soulshale-tablist`) loads through the ABI, starts its
/// timer and stops it again without a single plugin intervention: the public server records
/// its sessions for replays while it runs.
#[test]
fn tablist_plugin_runs_without_interventions() {
    let folder = build_external("tablist");
    let dir = std::env::temp_dir().join(format!("soulshale-plugin-tablist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins = dir.join("plugins");
    let library = built().join(loader::library_file(&library_name(&folder)));
    let id = install(&plugins, &folder, &library);
    let host = PluginHost::load(
        &plugins,
        Settings {
            enabled: true,
            skip_crashed: false,
            required: Vec::new(),
            data_version: 1,
            ..Settings::default()
        },
    );
    assert_eq!(host.plugins(), [id]);
    host.enable_all(&mut NoWorlds);
    assert_sleep_safe(&host);
    host.disable_all(&mut NoWorlds);
    assert_eq!(host.interventions(), 0, "the tab-list plugin intervened");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The distant terrain plugin (`soulshale-distant`) loads through the ABI, starts its
/// worker, answers a Distant Horizons client's session settings, level key question and
/// terrain request, and stops again without a single plugin intervention: it only reads
/// chunks, so servers that record their sessions for replays can run it.
#[test]
fn distant_plugin_runs_without_interventions() {
    let folder = build_external("distant");
    let dir = std::env::temp_dir().join(format!("soulshale-plugin-distant-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins = dir.join("plugins");
    let library = built().join(loader::library_file(&library_name(&folder)));
    let id = install(&plugins, &folder, &library);
    let host = PluginHost::load(
        &plugins,
        Settings {
            enabled: true,
            skip_crashed: false,
            required: Vec::new(),
            data_version: 1,
            ..Settings::default()
        },
    );
    assert_eq!(host.plugins(), [id]);
    host.enable_all(&mut NoWorlds);
    assert_sleep_safe(&host);
    let channel = "distant_horizons:msg";
    assert!(host.wants_channel(channel));
    let message = |id: u16, body: &[u8]| {
        let mut out = vec![0, 17];
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(body);
        out
    };
    // The client's session settings (39 bytes), its dimension's level key and a section.
    let mut config = vec![0u8];
    for v in [4096i32, 0, 0, 0, 20] {
        config.extend_from_slice(&v.to_be_bytes());
    }
    config.push(1);
    config.extend_from_slice(&256i32.to_be_bytes());
    config.push(1);
    for v in [4096i32, 50, 500] {
        config.extend_from_slice(&v.to_be_bytes());
    }
    host.plugin_message(EventWorlds::Own(None), 1, channel, &message(4, &config));
    host.plugin_message(
        EventWorlds::Own(None),
        1,
        channel,
        &message(3, b"\0\x13minecraft:overworld"),
    );
    let mut request = 1i32.to_be_bytes().to_vec();
    request.extend_from_slice(b"\0\x01x");
    request.extend_from_slice(&6i64.to_be_bytes());
    request.push(0);
    host.plugin_message(EventWorlds::Own(None), 1, channel, &message(7, &request));
    host.disable_all(&mut NoWorlds);
    assert_eq!(
        host.interventions(),
        0,
        "the distant terrain plugin intervened"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
