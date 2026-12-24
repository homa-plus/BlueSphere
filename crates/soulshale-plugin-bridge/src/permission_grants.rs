//! `commands.grant`/`revoke` for plugins: grants the host answers before the permission
//! provider. A change sends the player its command tree again and fires
//! `PERMISSIONS_CHANGED` on the global owner. So does what the provider itself announces
//! (`commands.permissions_changed`) and a changed operator level, once per tick.

use std::collections::{HashSet, VecDeque};

use soulshale_abi::Uuid;
use soulshale_abi::events::permission_change;
use soulshale_plugin_host::EndedGrant;
use soulshale_plugin_host::api::{Error, Result};

use crate::PluginFrame;

/// How many players get their command tree per tick after the provider's announcements: a tree
/// asks the provider for every node, so everybody's at once would hold up a full server.
const TREES_PER_TICK: usize = 8;

/// The longest permission node in bytes.
const MAX_NODE: usize = 256;

/// A plugin's grant for an online player; its handle.
pub(super) fn grant(
    global: &dyn PluginFrame,
    plugin: &str,
    player: Uuid,
    node: &str,
    value: bool,
    ticks: u32,
) -> Result<u64> {
    if node.is_empty() || node.len() > MAX_NODE {
        return Err(Error::invalid("a permission node has 1 to 256 bytes"));
    }
    let player = player.to_u128();
    if global
        .parts()
        .roster
        .players
        .connection(crate::player_list::Uuid(player))
        .is_none()
    {
        return Err(Error::not_found("the player is offline"));
    }
    let now = global
        .parts()
        .ticking
        .tick_times
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ticks();
    let until = (ticks > 0).then(|| now.saturating_add(u64::from(ticks)));
    let id = global
        .plugin()
        .plugins
        .grant_permission(plugin, player, node, value, until);
    changed(
        global,
        &[(player, node.to_owned())],
        permission_change::GRANTED,
    );
    Ok(id)
}

/// Ends a plugin's grant.
pub(super) fn revoke(global: &dyn PluginFrame, plugin: &str, grant: u64) -> Result<()> {
    let ended = global
        .plugin()
        .plugins
        .revoke_permission(plugin, grant)
        .ok_or_else(|| Error::not_found("no such grant of the plugin"))?;
    changed(global, &[ended], permission_change::REVOKED);
    Ok(())
}

/// The grants that ran out by server tick `tick` end (one atomic load while there are none).
pub fn expire(global: &dyn PluginFrame, tick: u64) {
    let ended = global.plugin().plugins.expire_permissions(tick);
    if !ended.is_empty() {
        changed(global, &ended, permission_change::EXPIRED);
    }
}

/// Tells the plugins which players' permissions the provider announced as changed or got
/// another operator level (its command tree went out with the change), and sends the next of
/// those `waiting` for their command tree theirs. On the global owner, once per tick; two
/// atomic loads while there is nothing.
pub fn announced(global: &dyn PluginFrame, waiting: &mut VecDeque<u128>) {
    let plugins = &global.plugin().plugins;
    let announced = plugins.take_announced_permissions();
    let operators = global.parts().roster.access.take_operator_changes();
    if announced.is_none() && operators.is_empty() && waiting.is_empty() {
        return;
    }
    let online = global.parts().roster.players.snapshot();
    if announced.is_some() || !operators.is_empty() {
        let announced = announced.unwrap_or_default();
        // A player who still waits keeps its place: it gets one tree, with the latest answers.
        let already: HashSet<u128> = waiting.iter().copied().collect();
        for player in online.iter().map(|p| p.uuid.0) {
            let tree = announced.concerns(player);
            if tree.is_none() && !operators.contains(&player) {
                continue;
            }
            if tree == Some(true) && !already.contains(&player) {
                waiting.push_back(player);
            }
            plugins.permissions_changed(player, "", permission_change::ANNOUNCED);
        }
    }
    let next: HashSet<u128> = waiting.drain(..waiting.len().min(TREES_PER_TICK)).collect();
    for player in online.iter().filter(|p| next.contains(&p.uuid.0)) {
        soulshale_command_exec::listed_permissions_changed(&global.parts(), global, player);
    }
}

/// A disabled plugin's grants end.
pub(super) fn plugin_disabled(global: &dyn PluginFrame, plugin: &str) {
    let ended = global.plugin().plugins.drop_plugin_grants(plugin);
    if !ended.is_empty() {
        changed(global, &ended, permission_change::REVOKED);
    }
}

/// The players of `ended` get their command trees again; `PERMISSIONS_CHANGED` fires for each
/// on the global owner.
fn changed(global: &dyn PluginFrame, ended: &[EndedGrant], change: u32) {
    let mut players: Vec<u128> = ended.iter().map(|(p, _)| *p).collect();
    players.sort_unstable();
    players.dedup();
    for &player in &players {
        soulshale_command_exec::permissions_changed(&global.parts(), global, player);
    }
    if !global
        .plugin()
        .plugins
        .wants(soulshale_abi::events::event::PERMISSIONS_CHANGED)
    {
        return;
    }
    let ended = ended.to_vec();
    global.queue_global(Box::new(move |global| {
        for (player, node) in &ended {
            global
                .plugin()
                .plugins
                .permissions_changed(*player, node, change);
        }
    }));
}
