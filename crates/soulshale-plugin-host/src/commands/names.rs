//! Who has which top-level command name: the one place that decides it, for the trees the server
//! gets, for `commands.taken_commands` and for the owners of `commands.server_commands`.
//!
//! The server's commands come first, then the plugins' trees in the order they were added:
//!
//! - A free name goes to the plugin that asks first.
//! - A name of the server goes to the plugin, and the server's command stays as
//!   `minecraft:<name>`, as in Paper's command map; also when it has that name already
//!   (`commands.bukkit-commands` adds one for every Vanilla command). The server keeps its name
//!   where a plugin has `minecraft:<name>`, and those of [`KEPT`].
//! - The Java layer takes no name the server also has as `minecraft:<name>`: it runs the Java
//!   plugins' commands itself.
//! - A plugin that runs inside another one takes no name of the server: its command becomes
//!   `<plugin id>:<name>`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::PoisonError;

use super::{Commands, Tree};
use crate::Inner;
use crate::lockcheck::{CheckedMutex, CheckedRwLock};

/// The namespace the server's command gets when a plugin takes its name.
const SERVER: &str = "minecraft";

/// The plugin that brings the Java plugins and their commands. Its trees for the names the
/// server keeps (`/help`, `/version`) are no loss: it runs such a line itself.
const PAPER_LAYER: &str = "openbukkit";

/// The commands that run and guard the server. While it also has them as `minecraft:<name>`, no
/// plugin takes them: a `stop` or `ban` from a console or a hosting panel is the server's.
const KEPT: [&str; 14] = [
    "ban",
    "ban-ip",
    "banlist",
    "deop",
    "kick",
    "op",
    "pardon",
    "pardon-ip",
    "reload",
    "save-all",
    "save-off",
    "save-on",
    "stop",
    "whitelist",
];

/// What became of the name a tree asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The tree has it.
    Own,
    /// The server has it; the tree has this name.
    Prefixed(String),
    /// The tree has no name: the asked one belongs to this plugin, or to the server (`None`).
    Taken(Option<u32>),
}

/// A name a plugin asked for and does not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TakenName {
    pub(crate) name: String,
    /// The id of the plugin that has it; empty for the server.
    pub(crate) owner: String,
    /// The name its command has instead; empty for none.
    pub(crate) given: String,
}

/// What is known of the names besides the trees.
#[derive(Debug, Default)]
pub(super) struct Known {
    /// The plugins' commands in the server's command tree: the id of the plugin by name.
    owners: CheckedRwLock<HashMap<String, String>>,
    /// The lost names (with the plugin) the log has named. Another plugin has each of them, or
    /// the server, so there are never many.
    logged: CheckedMutex<HashSet<(u32, String)>>,
}

/// Whether the name is in a namespace of the server's own commands.
fn of_the_server(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(namespace, _)| matches!(namespace, SERVER | "bukkit"))
}

/// How a plugin stands to the names of the server.
enum Asker {
    /// It takes them.
    Plugin,
    /// It runs inside another one and has this id: it takes none.
    Child(String),
    /// [`PAPER_LAYER`]: it takes those without a `minecraft:<name>`.
    JavaLayer,
}

/// The place of each tree; `server` are the names of the server's own commands.
fn assign(server: &[String], trees: &[Tree], asker: impl Fn(u32) -> Asker) -> Vec<Place> {
    let mut names: HashMap<Cow<'_, str>, Option<u32>> = server
        .iter()
        .map(|name| (Cow::Borrowed(name.as_str()), None))
        .collect();
    trees
        .iter()
        .map(|tree| {
            // A tree that starts with an argument is skipped with an error.
            if !tree.nodes.first().is_some_and(|root| root.literal) {
                return Place::Own;
            }
            let name = tree.name();
            let asked = names.get(name).copied();
            if let Some(Some(owner)) = asked {
                return Place::Taken(Some(owner));
            }
            let servers = asked.is_some();
            let asker = if servers || of_the_server(name) {
                asker(tree.plugin)
            } else {
                Asker::Plugin
            };
            if let Asker::Child(id) = &asker {
                let prefixed = format!("{id}:{name}");
                if let Some(owner) = names.get(prefixed.as_str()) {
                    return Place::Taken(owner.filter(|p| *p == tree.plugin));
                }
                names.insert(Cow::Owned(prefixed.clone()), Some(tree.plugin));
                return Place::Prefixed(prefixed);
            }
            if servers {
                let moved = format!("{SERVER}:{name}");
                match names.get(moved.as_str()) {
                    None => {
                        names.insert(Cow::Owned(moved), None);
                    }
                    Some(None) if matches!(asker, Asker::Plugin) && !KEPT.contains(&name) => {}
                    Some(_) => return Place::Taken(None),
                }
            }
            names.insert(Cow::Borrowed(name), Some(tree.plugin));
            Place::Own
        })
        .collect()
}

/// The place of each of `trees` on this server.
pub(super) fn places(inner: &Inner, trees: &[Tree]) -> Vec<Place> {
    assign(
        &inner.settings.server_commands,
        trees,
        |local| match inner.plugin(local) {
            Some(plugin) if plugin.parent.is_some() => Asker::Child(plugin.id().to_owned()),
            Some(plugin) if plugin.id() == PAPER_LAYER => Asker::JavaLayer,
            _ => Asker::Plugin,
        },
    )
}

impl Commands {
    /// The names `plugin` asked for that somebody else has.
    pub(crate) fn taken(&self, inner: &Inner, plugin: u32) -> Vec<TakenName> {
        let trees = self.trees.read().unwrap_or_else(PoisonError::into_inner);
        let places = places(inner, &trees);
        trees
            .iter()
            .zip(places)
            .filter(|(tree, _)| tree.plugin == plugin)
            .filter_map(|(tree, place)| taken_name(inner, tree, place))
            .collect()
    }

    /// Notes the names of the plugins' commands the server gets: all of them, or `late` ones
    /// besides those it has.
    pub(super) fn note_owners(&self, names: HashMap<String, String>, late: bool) {
        let owners = &self.known.owners;
        let mut owners = owners.write().unwrap_or_else(PoisonError::into_inner);
        if late {
            owners.extend(names);
        } else {
            *owners = names;
        }
    }

    /// The id of the plugin behind each plugin command of the server's command tree.
    pub(super) fn owners(&self) -> HashMap<String, String> {
        let owners = self.known.owners.read();
        owners.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The lines that tell, once per name, which names the plugins did not get.
    pub(super) fn new_losses(
        &self,
        inner: &Inner,
        trees: &[Tree],
        places: &[Place],
    ) -> Vec<String> {
        let logged = &self.known.logged;
        let mut logged = logged.lock().unwrap_or_else(PoisonError::into_inner);
        let mut lines: Vec<(u32, String)> = Vec::new();
        for (tree, place) in trees.iter().zip(places) {
            let Some(taken) = taken_name(inner, tree, place.clone()) else {
                continue;
            };
            let plugin = inner.plugin(tree.plugin);
            let id = plugin.as_ref().map_or("", |p| p.id());
            if (taken.owner.is_empty() && id == PAPER_LAYER)
                || !logged.insert((tree.plugin, taken.name.clone()))
            {
                continue;
            }
            let at = lines.iter().position(|(p, _)| *p == tree.plugin);
            let at = at.unwrap_or_else(|| {
                let start = format!("[{id}] Command names that were taken already:");
                lines.push((tree.plugin, start));
                lines.len() - 1
            });
            let Some((_, line)) = lines.get_mut(at) else {
                continue;
            };
            let comma = if line.ends_with(':') { "" } else { "," };
            let owner = match taken.owner.as_str() {
                "" => "the server",
                owner => owner,
            };
            // Writing to a string cannot fail.
            let _ = write!(line, "{comma} /{} ({owner} has it", taken.name);
            if !taken.given.is_empty() {
                let _ = write!(line, "; use /{}", taken.given);
            }
            line.push(')');
        }
        lines.into_iter().map(|(_, line)| line).collect()
    }

    /// Forgets which names of a plugin that goes the log has named.
    pub(super) fn forget_losses(&self, plugin: u32) {
        let logged = &self.known.logged;
        let mut logged = logged.lock().unwrap_or_else(PoisonError::into_inner);
        logged.retain(|(p, _)| *p != plugin);
    }
}

/// The loss of a tree; `None` when it has its name, or a tree of the same plugin has it.
fn taken_name(inner: &Inner, tree: &Tree, place: Place) -> Option<TakenName> {
    let (owner, given) = match place {
        Place::Own => return None,
        Place::Taken(Some(owner)) if owner == tree.plugin => return None,
        Place::Taken(Some(owner)) => {
            let owner = inner.plugin(owner)?;
            (owner.id().to_owned(), String::new())
        }
        Place::Taken(None) => (String::new(), String::new()),
        Place::Prefixed(given) => (String::new(), given),
    };
    Some(TakenName {
        name: tree.name().to_owned(),
        owner,
        given,
    })
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
