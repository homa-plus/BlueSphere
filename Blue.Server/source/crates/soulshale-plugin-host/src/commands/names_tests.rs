//! Who gets which command name, and what the plugins and the log hear of it.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

use std::sync::atomic::Ordering;

use crate::api::route::tests::plugin_named;
use crate::children::tests::Hosted;
use crate::{Plugin, Settings};

/// A server with `/tp`, and with `/help` also as `/minecraft:help` (`commands.bukkit-commands`).
fn server(name: &str) -> Hosted {
    let server_commands = [
        "tp",
        "help",
        "op",
        "stop",
        "minecraft:help",
        "minecraft:stop",
    ]
    .map(str::to_owned)
    .to_vec();
    Hosted::with(
        name,
        Settings {
            server_commands,
            ..Settings::default()
        },
    )
}

/// `<name> <owner> <given>` of each name the plugin did not get.
fn taken(hosted: &Hosted, plugin: &Plugin) -> Vec<String> {
    let inner = &hosted.host.inner;
    let taken = inner.commands.taken(inner, plugin.local).into_iter();
    taken
        .map(|t| format!("{} {} {}", t.name, t.owner, t.given))
        .collect()
}

fn names(trees: Vec<crate::CommandTree>) -> Vec<String> {
    let name = |t: crate::CommandTree| format!("{} {}", t.root.name, t.plugin);
    trees.into_iter().map(name).collect()
}

fn losses(hosted: &Hosted) -> Vec<String> {
    let inner = &hosted.host.inner;
    let trees = inner.commands.trees.read().expect("no panic");
    let places = super::places(inner, &trees);
    inner.commands.new_losses(inner, &trees, &places)
}

#[test]
fn a_plugin_learns_which_names_it_did_not_get() {
    let hosted = server("names");
    let first = plugin_named(&hosted.host, "builder", None);
    let second = plugin_named(&hosted.host, "edit", None);
    for name in ["br", "tp", "tp"] {
        hosted.command(&first, name);
    }
    for name in ["br", "tp", "help", "tree"] {
        hosted.command(&second, name);
    }
    assert_eq!(
        taken(&hosted, &first),
        [] as [&str; 0],
        "its own second `tp` is no loss, the server's one gave way"
    );
    // Known at once, also in `load`.
    assert_eq!(taken(&hosted, &second), ["br builder ", "tp builder "]);
    assert_eq!(
        losses(&hosted),
        [
            "[edit] Command names that were taken already: /br (builder has it), \
             /tp (builder has it)"
        ]
    );
    assert_eq!(losses(&hosted), [] as [&str; 0], "each name once");

    let trees = names(hosted.host.command_trees());
    assert_eq!(
        trees,
        ["br builder", "tp builder", "help edit", "tree edit"]
    );
    let owners = hosted.host.command_owners();
    assert_eq!(owners.get("tp").map(String::as_str), Some("builder"));
    assert_eq!(owners.get("tree").map(String::as_str), Some("edit"));
    assert_eq!(owners.get("minecraft:tp"), None);
    assert_eq!(owners.get("help").map(String::as_str), Some("edit"));
    assert_eq!(owners.get("minecraft:help"), None);

    // The names of a plugin that goes are free for the one that waits.
    hosted.host.inner.unload(&first);
    assert_eq!(taken(&hosted, &second), [] as [&str; 0]);
    assert!(hosted.host.take_commands_rebuild());
    let trees = names(hosted.host.command_trees());
    assert_eq!(trees, ["br edit", "tp edit", "help edit", "tree edit"]);
    assert_eq!(hosted.host.command_owners().len(), 4);
    // Without plugins the server has its names again.
    hosted.host.inner.unload(&second);
    assert!(hosted.host.take_commands_rebuild());
    assert_eq!(names(hosted.host.command_trees()), [] as [&str; 0]);
    assert_eq!(hosted.host.command_owners().len(), 0);
}

#[test]
fn a_plugin_gets_the_commands_that_run_the_server_until_it_goes() {
    let hosted = server("stop");
    let first = plugin_named(&hosted.host, "builder", None);
    hosted.command(&first, "stop");
    hosted.command(&first, "op");
    assert_eq!(taken(&hosted, &first), [] as [&str; 0]);
    assert_eq!(losses(&hosted), [] as [&str; 0]);
    let trees = names(hosted.host.command_trees());
    assert_eq!(trees, ["stop builder", "op builder"]);
    assert_eq!(hosted.host.command_owners().get("minecraft:stop"), None);

    hosted.host.inner.unload(&first);
    assert!(hosted.host.take_commands_rebuild(), "the names go back");
    assert_eq!(names(hosted.host.command_trees()), [] as [&str; 0]);
}

/// WebAssembly plugins run as children of their layer: none of them replaces a command of the
/// server, whether that has its `minecraft:<name>` (`stop`) or not (`op`).
#[test]
fn a_child_never_gets_the_commands_that_run_the_server() {
    let hosted = server("child-stop");
    let shop = hosted.child("shop");
    for name in ["stop", "op", "minecraft:stop"] {
        hosted.command(&shop, name);
    }
    let trees = names(hosted.host.command_trees());
    assert_eq!(
        trees,
        ["shop:stop shop", "shop:op shop", "shop:minecraft:stop shop"]
    );
}

#[test]
fn the_server_keeps_a_name_when_a_plugin_has_the_namespaced_one() {
    let hosted = server("namespaced");
    let first = plugin_named(&hosted.host, "builder", None);
    hosted.command(&first, "minecraft:help");
    hosted.command(&first, "help");
    assert_eq!(taken(&hosted, &first), ["help  "]);
}

#[test]
fn a_child_gets_a_name_of_the_server_only_with_its_id() {
    let hosted = server("prefixed");
    let shop = hosted.child("shop");
    let native = plugin_named(&hosted.host, "warps", None);
    for name in ["tp", "minecraft:tp", "shop"] {
        hosted.command(&shop, name);
    }
    hosted.command(&native, "tp");
    assert_eq!(
        taken(&hosted, &shop),
        ["tp  shop:tp", "minecraft:tp  shop:minecraft:tp"]
    );
    assert_eq!(taken(&hosted, &native), [] as [&str; 0]);
    assert_eq!(
        losses(&hosted),
        [
            "[shop] Command names that were taken already: /tp (the server has it; use /shop:tp), \
             /minecraft:tp (the server has it; use /shop:minecraft:tp)"
        ]
    );
    let trees = names(hosted.host.command_trees());
    assert_eq!(
        trees,
        [
            "shop:tp shop",
            "shop:minecraft:tp shop",
            "shop shop",
            "tp warps"
        ]
    );
}

#[test]
fn the_paper_layer_leaves_names_to_the_server_without_a_line() {
    let hosted = server("layer");
    let warps = plugin_named(&hosted.host, "warps", None);
    let layer = plugin_named(&hosted.host, "openbukkit", None);
    hosted.command(&warps, "warp");
    hosted.command(&layer, "help");
    assert_eq!(losses(&hosted), [] as [&str; 0]);
    assert_eq!(taken(&hosted, &layer), ["help  "]);
    // A name of another plugin is worth a line.
    hosted.command(&layer, "warp");
    assert_eq!(
        losses(&hosted),
        ["[openbukkit] Command names that were taken already: /warp (warps has it)"]
    );
}

#[test]
fn a_late_command_has_an_owner_once_the_server_has_it() {
    let hosted = server("late");
    let first = plugin_named(&hosted.host, "builder", None);
    hosted.command(&first, "br");
    assert_eq!(hosted.host.command_trees().len(), 1);
    let inner = &hosted.host.inner;
    inner.phase.store(crate::RUNNING, Ordering::Release);
    hosted.command(&first, "tree");
    hosted.command(&first, "br");
    assert_eq!(hosted.host.command_owners().len(), 1);
    let late = hosted.host.late_command_trees().expect("a late tree");
    assert_eq!(names(late), ["tree builder"]);
    assert_eq!(hosted.host.command_owners().len(), 2);
}
