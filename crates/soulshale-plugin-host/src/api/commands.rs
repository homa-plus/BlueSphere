//! `soulshale.commands`: the host side of [`soulshale_abi::commands`].

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the types of the definition"
)]
use soulshale_abi::commands::*;
#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the definition's types"
)]
use soulshale_abi::{
    Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut, ItemStack,
    Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid, Value, Vec3,
    WorldHandle,
};

soulshale_abi::soulshale_commands!(crate::api::generate::host_interface {
    global CommandsGlobal, read CommandsRead, write CommandsWrite, host CommandsHost;
});

use std::sync::PoisonError;

use soulshale_abi::status;

use crate::api::{Error, HostCall, Result};
use crate::permissions::{NodeDefault, check_node};
use crate::{Inner, Plugin};

/// The longest permission node in bytes.
const MAX_NODE: usize = 256;

/// `commands.run`. On a view that cannot let the line run in its place, the line waits for the
/// world's next apply point ([`super::write_behind`]): it answers at once whether its command
/// is known and parses, with no successes and no result, and a line that does not parse tells
/// the sender now and never runs.
pub(crate) fn run_or_queue(
    raw: Ctx,
    world: WorldHandle,
    from: &Sender,
    line: &str,
) -> Result<CommandResult> {
    use super::write_behind::QueuedWrite;
    let mut answer = None;
    super::write_or_queue(
        raw,
        super::Subject::World(world),
        |w| CommandsWrite::run(w, world, from, line),
        |_, w| {
            let ahead = w
                .command_ahead(from, line)
                .ok_or_else(Error::wrong_owner)?;
            let (from, line) = (*from, line.to_owned());
            let write: QueuedWrite = Box::new(move |w: &mut dyn super::World| {
                if ahead.parsed == 0 {
                    return Ok(());
                }
                CommandsWrite::run(w, world, &from, &line).map(drop)
            });
            Ok((ahead, (None, Vec::new(), write)))
        },
        |result| {
            answer = Some(result);
            Ok(())
        },
    )?;
    answer.ok_or_else(Error::wrong_owner)
}

impl Inner {
    /// Registers who has a permission node when no provider decides. A child plugin does so
    /// only for a node of its own ([`check_node`]) that no other plugin registered.
    pub(crate) fn register_permission(
        &self,
        plugin: &Plugin,
        node: &str,
        fallback: u32,
    ) -> Result<()> {
        if node.is_empty() || node.len() > MAX_NODE {
            return Err(Error::invalid("a permission node has 1 to 256 bytes"));
        }
        if fallback > permission_default::NOT_OP {
            return Err(Error::invalid("unknown permission default"));
        }
        check_node(self, plugin, node)?;
        let mut defaults = self
            .permission_defaults
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if plugin.parent.is_some() && defaults.get(node).is_some_and(|d| d.plugin != plugin.local) {
            return Err(Error::new(
                status::DENIED,
                format!("another plugin registered the permission node {node}"),
            ));
        }
        if !defaults.contains_key(node) {
            let own = || defaults.values().filter(|d| d.plugin == plugin.local);
            crate::quota::node(plugin, || own().count())?;
        }
        let default = NodeDefault {
            plugin: plugin.local,
            fallback,
        };
        defaults.insert(node.to_owned(), default);
        Ok(())
    }
}

impl CommandsHost for HostCall<'_> {
    fn add(&self, spec: &CommandSpec) -> Result<()> {
        // Also after `load`: the server adds the tree in its next tick.
        if !self.inner.may_register(self.plugin) && !self.inner.is_running() {
            return Err(Error::wrong_phase());
        }
        self.inner.commands.register(self.inner, self.plugin, spec)
    }

    fn register_permission(&self, node: &str, fallback: u32) -> Result<()> {
        self.inner.register_permission(self.plugin, node, fallback)
    }

    fn has_permission(&self, player: Uuid, node: &str) -> Result<bool> {
        let server = self.inner.server().ok_or_else(Error::wrong_phase)?;
        let player = player.to_u128();
        let operator = server.is_operator(player);
        Ok(crate::permissions::has_permission(
            self.inner, player, node, operator, None,
        ))
    }

    fn permission_state(&self, player: Uuid, node: &str) -> Result<u32> {
        self.inner.server().ok_or_else(Error::wrong_phase)?;
        crate::permissions::permission_state(self.inner, player.to_u128(), node)
    }

    fn permissions_changed(&self, player: Option<&Uuid>, commands: bool) -> Result<()> {
        self.inner
            .announce_permissions(self.plugin.local, player.map(|p| p.to_u128()), commands)
    }

    fn remove(&self, name: &str) -> Result<bool> {
        Ok(self.inner.commands.remove(self.plugin.local, name))
    }

    fn taken_commands(&self, out: &mut dyn FnMut(&TakenCommand)) -> Result<()> {
        for taken in &self.inner.commands.taken(self.inner, self.plugin.local) {
            out(&TakenCommand {
                size: soulshale_abi::size_of::<TakenCommand>(),
                name: Str::new(&taken.name),
                owner: Str::new(&taken.owner),
                given: Str::new(&taken.given),
            });
        }
        Ok(())
    }
}

/// Unused: keeps the status module named for the definition's documentation.
const _: i32 = status::OK;
