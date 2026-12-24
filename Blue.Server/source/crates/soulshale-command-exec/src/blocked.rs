//! `commands.blocked`: commands nobody may run. A blocked node needs a permission level above
//! the owner level 4 ([`BLOCKED_LEVEL`]), so no player, operator, command block, function or
//! console line meets it, and it is left out of the command tree players get. Only the `admin`
//! source of the control socket runs at that level.

use soulshale_command::tree::{NodeId, Requirement};

use super::CommandDispatcher;

/// The permission level of blocked commands and of the control socket's `admin` source.
pub const BLOCKED_LEVEL: u8 = 5;

/// Labels of one command that are trees of their own: an entry for one is meant for all. The
/// other aliases (`tp`, `xp`, `w`, `?`) redirect to their command in the tree.
const LABELS: [&[&str]; 3] = [
    &["soulshale", "soul"],
    &["plugins", "pl"],
    &["version", "ver", "about"],
];

/// A command's name without its namespace (`minecraft:stop` → `stop`).
fn base_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, base)| base)
}

/// Whether the top-level name `name` is the command `wanted` of an entry.
fn same_command(name: &str, wanted: &str) -> bool {
    let name = base_name(name);
    let wanted = base_name(wanted);
    name == wanted
        || LABELS
            .iter()
            .any(|labels| labels.contains(&name) && labels.contains(&wanted))
}

/// The top-level command `top` is a name of: what it redirects to, else itself.
fn command_of(d: &CommandDispatcher, commands: &[NodeId], top: NodeId) -> NodeId {
    d.node(top)
        .and_then(|n| n.redirect)
        .filter(|target| commands.contains(target))
        .unwrap_or(top)
}

/// The top-level nodes.
fn commands(d: &CommandDispatcher) -> Vec<NodeId> {
    d.node(CommandDispatcher::ROOT)
        .map(|n| n.children.clone())
        .unwrap_or_default()
}

/// The commands the first word `wanted` of an entry names, by any of their names.
fn named(d: &CommandDispatcher, commands: &[NodeId], wanted: &str) -> Vec<NodeId> {
    commands
        .iter()
        .filter(|top| {
            d.node(**top)
                .is_some_and(|n| same_command(n.name(), wanted))
        })
        .map(|top| command_of(d, commands, *top))
        .collect()
}

/// Blocks the commands of `entries` (`"stop"`, `"soulshale backup"`) in the tree, with every
/// alias; again after plugins added their commands.
pub fn block(d: &mut CommandDispatcher, entries: &[String]) {
    let blocked = Requirement {
        level: BLOCKED_LEVEL,
        permission: None,
        node_decides: false,
    };
    let commands = commands(d);
    for entry in entries {
        let mut words = entry.split_whitespace();
        let Some(command) = words.next() else {
            continue;
        };
        let path: Vec<&str> = words.collect();
        for target in named(d, &commands, command) {
            if !path.is_empty() {
                if let Some(node) = path
                    .iter()
                    .try_fold(target, |node, word| d.child(node, word))
                {
                    d.set_requirement(node, blocked);
                }
                continue;
            }
            for &top in &commands {
                if command_of(d, &commands, top) == target {
                    d.set_requirement(top, blocked);
                }
            }
        }
    }
}

/// The entry of `entries` that blocks the command line `line` (without the slash) in the tree
/// `d`, or `None`.
pub fn blocked_by<'a>(d: &CommandDispatcher, line: &str, entries: &'a [String]) -> Option<&'a str> {
    let words: Vec<&str> = line
        .trim()
        .trim_start_matches('/')
        .split_whitespace()
        .collect();
    let (command, rest) = words.split_first()?;
    let commands = commands(d);
    let typed = named(d, &commands, command);
    entries.iter().map(String::as_str).find(|entry| {
        let mut wanted = entry.split_whitespace();
        wanted.next().is_some_and(|w| {
            same_command(command, w)
                || named(d, &commands, w)
                    .iter()
                    .any(|node| typed.contains(node))
        }) && {
            let path: Vec<&str> = wanted.collect();
            path.len() <= rest.len() && path.iter().zip(rest).all(|(a, b)| a == b)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source(u8);

    impl soulshale_command::Source for Source {
        fn permission_level(&self) -> u8 {
            self.0
        }

        fn online_player_names(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn entries() -> Vec<String> {
        [
            "stop",
            "save-off",
            "soulshale backup",
            "soul pregen",
            "teleport",
            "w",
            "xp add",
            "pl",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn dispatcher(blocked: &[String]) -> CommandDispatcher {
        let mut config = soulshale_config::Config::from_parts(
            soulshale_config::ServerProperties::default(),
            soulshale_config::toml::Table::new(),
            &soulshale_config::EnvOverrides::default(),
        )
        .expect("default configuration");
        config.server.commands.bukkit_commands = true;
        config.server.debug.session_recording = true;
        let mut d =
            super::super::build_dispatcher(soulshale_command::limits::Limits::default(), &config);
        block(&mut d, blocked);
        d
    }

    #[test]
    fn blocked_commands_need_the_admin_level() {
        let d = dispatcher(&entries());
        let (console, admin) = (Source(4), Source(BLOCKED_LEVEL));
        for line in [
            "stop",
            "minecraft:stop",
            "save-off",
            "soulshale backup",
            "soul backup",
            "soulshale pregen status",
            "tp 1 2 3",
            "minecraft:tp 1 2 3",
            "teleport 1 2 3",
            "msg @s hello",
            "tell @s hello",
            "experience add @s 1",
            "minecraft:xp add @s 1",
            "plugins",
            "bukkit:pl",
        ] {
            assert!(d.parse_command(line, &console).is_err(), "{line} runs");
        }
        for line in ["stop", "save-off", "soulshale backup"] {
            assert!(
                d.parse_command(line, &admin).is_ok(),
                "{line} fails for the admin"
            );
        }
        for line in [
            "save-on",
            "time set day",
            "xp query @s levels",
            "soulshale status",
            "soul session mark odd",
        ] {
            assert!(d.parse_command(line, &console).is_ok(), "{line} blocked");
        }
        let open = dispatcher(&[]);
        assert!(open.parse_command("stop", &console).is_ok());
        assert!(open.parse_command("soulshale backup", &console).is_ok());
    }

    #[test]
    fn finds_the_entry_of_a_line() {
        let entries = entries();
        let d = dispatcher(&entries);
        let blocked_by = |line, entries| blocked_by(&d, line, entries);
        assert_eq!(
            blocked_by("/minecraft:tp 1 2 3", &entries),
            Some("teleport")
        );
        assert_eq!(blocked_by("tell @s hello", &entries), Some("w"));
        assert_eq!(blocked_by("experience add @s 1", &entries), Some("xp add"));
        assert_eq!(blocked_by("xp query @s levels", &entries), None);
        assert_eq!(blocked_by("/minecraft:stop", &entries), Some("stop"));
        assert_eq!(
            blocked_by("soul backup list", &entries),
            Some("soulshale backup")
        );
        assert_eq!(
            blocked_by("soulshale pregen start", &entries),
            Some("soul pregen")
        );
        assert_eq!(blocked_by("soulshale status", &entries), None);
        assert_eq!(blocked_by("stopwatch create a", &entries), None);
        assert_eq!(blocked_by("", &entries), None);
    }
}
