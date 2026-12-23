//! The menus over the slots of a player that respawns stay open, as on Paper, where the player
//! that respawns is the one that died. Here the respawned player is a new entity, maybe in
//! another world: the menus go over to it. No slot is copied, they show the slots of whoever
//! owns them now.

use super::{Binding, Packet, Storage};
use crate::menu::container::{ContainerMenu, close, with_player, with_view};
use crate::state::Level;
use soulshale_world::entity::EntityId;

/// The menus here over the slots of the player `owner`, which respawns in this world as
/// `respawned`, show the slots of that one now.
pub fn follow(level: &mut Level, owner: EntityId, respawned: EntityId) {
    for (_, player) in level.entities.all_players_mut() {
        if let Some(menu) = player.inventory.container.as_deref_mut() {
            menu.storage = followed(menu.storage, owner, respawned);
        }
    }
}

/// Parks the menus here over the slots of the player `owner`, which respawns in another world:
/// until their [`Binding`] ticks there, they take no click.
pub fn park(level: &mut Level, owner: EntityId) -> Vec<Binding> {
    let mut parked = Vec::new();
    for (_, player) in level.entities.all_players_mut() {
        let spectator = player.game_mode == soulshale_config::GameMode::Spectator;
        let Some(menu) = player.inventory.container.as_deref_mut() else {
            continue;
        };
        let storage = menu.storage;
        if !matches!(storage, Storage::Player(id, _) if id == owner) {
            continue;
        }
        put_away(menu, Vec::new());
        // Nothing but the owner ends it, as in a menu opened across worlds.
        menu.reachable = false;
        parked.push(Binding {
            viewer: menu.player,
            session: menu.session,
            storage,
            identities: [None, None],
            spectator,
        });
    }
    parked
}

fn followed(storage: Storage, owner: EntityId, respawned: EntityId) -> Storage {
    match storage {
        Storage::Player(id, ender) if id == owner => Storage::Player(respawned, ender),
        other => other,
    }
}

fn put_away(menu: &mut ContainerMenu, queue: Vec<Packet>) {
    menu.storage = Storage::Local;
    menu.plugin = true;
    menu.remote = Some(queue);
}

impl Binding {
    /// Goes over from the player `owner` to the one it respawned as; `false` when the menu
    /// shows other slots.
    pub fn follow(&mut self, owner: EntityId, respawned: EntityId) -> bool {
        let followed = followed(self.storage, owner, respawned);
        let changed = followed != self.storage;
        self.storage = followed;
        changed
    }

    /// The menu after its owner respawned: what the viewer did meanwhile does nothing but close
    /// it, and its client gets every slot again.
    pub fn resume(&self, home: &mut Level, target: &mut Level) {
        let Some(player) = home.entities.player_by_uuid(self.viewer) else {
            return;
        };
        with_player(home, player, |inv, _, _, pos, _, sink| {
            let Some(menu) = self.parked(inv.container.as_deref_mut()) else {
                return;
            };
            let queue = self.unpark(menu);
            if self.valid(menu, target) {
                with_view(inv, target, pos, None, None, |view| {
                    crate::menu::send_all(view, sink);
                });
            }
            if let Some(menu) = inv.container.as_deref_mut() {
                put_away(menu, queue);
            }
        });
    }

    /// [`Self::resume`] of a menu whose owner respawned in the viewer's own world: it is an
    /// ordinary one of that world from here on.
    pub fn settle(self, home: &mut Level) {
        let Some(player) = home.entities.player_by_uuid(self.viewer) else {
            return;
        };
        with_player(home, player, |inv, home, who, pos, drops, sink| {
            let Some(menu) = self.parked(inv.container.as_deref_mut()) else {
                return;
            };
            let queue = self.unpark(menu);
            if queue.is_empty() {
                with_view(inv, home, pos, None, None, |view| {
                    crate::menu::send_all(view, sink);
                });
            } else {
                close(inv, home, who, drops, None);
            }
        });
    }

    fn parked<'a>(&self, menu: Option<&'a mut ContainerMenu>) -> Option<&'a mut ContainerMenu> {
        menu.filter(|m| m.remote.is_some() && m.session == self.session)
    }

    /// The menu over its slots again; what is left of its queue is the client's close.
    fn unpark(&self, menu: &mut ContainerMenu) -> Vec<Packet> {
        let window = menu.state.container_id;
        menu.storage = self.storage;
        menu.plugin = false;
        let mut queue = menu.remote.take().unwrap_or_default();
        queue.retain(|p| matches!(p, Packet::ContainerClose(c) if c.container_id == window));
        queue
    }
}
