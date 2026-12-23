//! Turning native plugins off and on while the server runs, with real libraries: nothing calls
//! a plugin that is off, also not while its event handler still runs on another thread, and it
//! starts anew afterwards.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test: a failed step fails it"
)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use soulshale_plugin_host::{EventWorlds, NoWorlds, PluginHost, Settings, Switched, loader};

const TEST_PLUGIN: &str = "crates/soulshale-plugin-host/tests/plugins/switch";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Builds the plugins in the target directory of the other plugin tests.
fn build(packages: &[&str]) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root().join("target"), PathBuf::from)
        .join("plugin-tests");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(root()).args(["build", "-q"]);
    command.arg("--target-dir").arg(&target);
    for package in packages {
        command.args(["-p", package]);
    }
    assert!(command.status().expect("run cargo").success());
    match std::env::var_os("CARGO_BUILD_TARGET") {
        Some(triple) => target.join(triple).join("debug"),
        None => target.join("debug"),
    }
}

fn install(plugins: &Path, built: &Path, id: &str, library: &str, manifest: &str) {
    let package = plugins.join(id);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("plugin.toml"), manifest).unwrap();
    let file = loader::library_file(library);
    std::fs::copy(built.join(&file), package.join(&file)).unwrap();
}

struct Test {
    dir: PathBuf,
    host: PluginHost,
    tick: u64,
}

impl Test {
    fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("calls.txt")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    fn forget_calls(&self) {
        let _ = std::fs::remove_file(self.dir.join("calls.txt"));
    }

    fn chat(&self, message: &str) {
        self.host
            .player_chat(EventWorlds::Own(None), 1, "Alex", message, &[1]);
    }

    fn tick(&mut self) {
        self.tick += 1;
        self.host.run_global_tasks(self.tick, &mut NoWorlds);
        self.host.finish_switches(&mut NoWorlds);
    }

    fn off(&self, id: &str) -> Result<Receiver<Switched>, String> {
        let (tx, rx) = channel();
        let reply = Box::new(move |end| tx.send(end).unwrap());
        self.host.turn_off(id, &mut NoWorlds, reply).map(|unsaved| {
            assert_eq!(unsaved, None);
            rx
        })
    }

    fn on(&self, id: &str) -> Result<Receiver<Switched>, String> {
        let (tx, rx) = channel();
        let reply = Box::new(move |end| tx.send(end).unwrap());
        self.host.turn_on(id, reply).map(|unsaved| {
            assert_eq!(unsaved, None);
            rx
        })
    }

    fn has_command(&self) -> bool {
        self.host
            .command_trees()
            .iter()
            .any(|t| t.root.name == "switchy")
    }

    fn runs(&self, id: &str) -> bool {
        self.host.plugins().iter().any(|p| p == id)
    }

    fn list(&self) -> String {
        std::fs::read_to_string(self.dir.join("plugins/disabled-plugins.txt")).unwrap()
    }
}

#[test]
fn a_native_plugin_is_turned_off_and_on() {
    let built = build(&[
        "soulshale-switch-plugin",
        "soulshale-example-hello",
        "soulshale-example-generator",
    ]);
    let dir = std::env::temp_dir().join(format!("soulshale-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins = dir.join("plugins");
    let manifest =
        |folder: &str| std::fs::read_to_string(root().join(folder).join("plugin.toml")).unwrap();
    let switchy = manifest(TEST_PLUGIN);
    install(
        &plugins,
        &built,
        "switchy",
        "soulshale_switch_plugin",
        &switchy,
    );
    let hello = format!("{}\ndepends = [\"switchy\"]\n", manifest("examples/hello"));
    install(&plugins, &built, "hello", "soulshale_example_hello", &hello);
    let generator = manifest("examples/generator");
    install(
        &plugins,
        &built,
        "generator",
        "soulshale_example_generator",
        &generator,
    );
    std::fs::write(
        plugins.join("disabled-plugins.txt"),
        "native:generator\nwasm:gone\n",
    )
    .unwrap();
    // SAFETY: this binary has one test, and no other thread runs yet.
    unsafe { std::env::set_var("SOULSHALE_SWITCH_OUT", &dir) };
    let settings = || Settings {
        enabled: true,
        data_version: 1,
        required: vec!["Switchy".to_owned()],
        ..Settings::default()
    };
    let mut test = Test {
        host: PluginHost::load(&plugins, settings()),
        dir,
        tick: 0,
    };
    test.host.enable_all(&mut NoWorlds);
    assert!(test.runs("switchy") && test.runs("hello") && !test.runs("generator"));
    test.tick();
    assert_eq!(test.calls(), ["load 1", "enable", "task"]);

    // Another plugin needs it.
    let needed = test.off("switchy").unwrap_err();
    assert!(needed.contains("Hello"), "{needed}");
    let hello = test.off("hello").unwrap();
    test.tick();
    assert_eq!(hello.try_recv().unwrap(), Switched::Off { pack: false });

    // Turned off while its handler runs on another thread.
    test.forget_calls();
    let slow = {
        let host = test.host.clone();
        #[allow(clippy::disallowed_methods, reason = "a test thread")]
        std::thread::spawn(move || {
            host.player_chat(EventWorlds::Own(None), 1, "Alex", "slow", &[1]);
        })
    };
    while test.calls().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let off = test.off("switchy").unwrap();
    test.chat("hi");
    test.tick();
    assert_eq!(test.calls(), ["chat slow", "disable"]);
    assert!(off.try_recv().is_err(), "the handler still runs");
    assert!(test.on("switchy").is_err(), "it has not ended yet");
    assert!(!test.has_command());
    std::fs::write(test.dir.join("go"), "").unwrap();
    slow.join().unwrap();
    test.tick();
    assert_eq!(off.try_recv().unwrap(), Switched::Off { pack: false });
    test.chat("hi");
    test.tick();
    assert_eq!(test.calls(), ["chat slow", "disable", "slow ended"]);
    assert_eq!(test.off("switchy").unwrap_err(), "it is off already");
    let entry = test.host.list().into_iter().find(|e| e.name == "Switchy");
    assert!(entry.is_some_and(|e| !e.enabled && e.reason.contains("turned off")));
    test.host.review_required();
    assert_eq!(test.host.missing_required().len(), 1);
    assert!(test.list().contains("native:switchy\n"));
    assert!(test.list().contains("wasm:gone\n"));

    // It stays off at the next start, and what needs it does not start.
    let next = PluginHost::load(&test.dir.join("plugins"), settings());
    assert_eq!(next.plugins(), [] as [String; 0]);
    drop(next);
    let hello = test.on("hello").unwrap_err();
    assert!(hello.contains("switchy"), "{hello}");

    // On again: a fresh copy, whose statics start anew.
    test.forget_calls();
    let on = test.on("switchy").unwrap();
    assert_eq!(test.calls(), ["load 1"]);
    test.tick();
    assert_eq!(on.try_recv().unwrap(), Switched::On { pack: false });
    test.chat("hi");
    test.tick();
    assert_eq!(test.calls(), ["load 1", "enable", "chat hi", "task"]);
    assert!(test.has_command());
    assert!(!test.list().contains("native:switchy"));
    test.host.review_required();
    assert_eq!(test.host.missing_required(), []);
    let hello = test.on("hello").unwrap();
    test.tick();
    assert_eq!(hello.try_recv().unwrap(), Switched::On { pack: false });

    // A crashed one starts again.
    test.chat("crash");
    test.tick();
    assert!(!test.runs("switchy"));
    test.forget_calls();
    let on = test.on("switchy").unwrap();
    test.tick();
    test.tick();
    assert_eq!(on.try_recv().unwrap(), Switched::On { pack: false });
    assert_eq!(test.calls()[..2], ["load 1", "enable"]);

    // World generation is read at the start only.
    let generator = test.on("generator").unwrap();
    test.tick();
    let end = generator.try_recv().unwrap();
    assert!(matches!(end, Switched::NextStart(_)), "{end:?}");
    assert!(!test.runs("generator") && !test.list().contains("native:generator"));

    test.host.disable_all(&mut NoWorlds);
    let _ = std::fs::remove_dir_all(&test.dir);
}
