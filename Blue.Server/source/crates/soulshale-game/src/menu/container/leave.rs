//! How the menu of a player that leaves the server or its dead body closes.
use super::{Drop, Opener, close, close_as, give_back, with_player};
use crate::inventory::PlayerInventory;
use crate::item::ItemStack;
use crate::level::Level;
use soulshale_world::entity::EntityId;

/// The open menu of a player that leaves closes before its quit event, whose handlers find it
/// closed; those of the close event read and write the player. Returns what drops of it.
pub fn close_leaving(level: &mut Level, player: EntityId) -> Vec<Drop> {
    let mut drops = Vec::new();
    with_player(level, player, |inv, level, who, _, _, _| {
        let who = Opener {
            disconnected: true,
            ..who
        };
        close(inv, level, who, &mut drops, None);
    });
    drops
}

/// The open menu of a player that just died closes on the server's side (its client hears of it),
/// with the player readable and writable for the handlers. Returns what drops of it, as when the
/// dead player respawns.
pub fn close_dead(level: &mut Level, player: EntityId) -> Vec<Drop> {
    let mut drops = Vec::new();
    with_player(level, player, |inv, level, who, _, _, sink| {
        let who = Opener {
            disconnected: true,
            ..who
        };
        let why = crate::hooks::codes::menu_flag::UNUSABLE;
        close_as(inv, level, who, &mut drops, Some(sink), why);
    });
    drops
}

/// `Player.remove` of a player that left: the open menu closes and the inventory menu's
/// carried stack and crafting grid drop (before the player is saved).
pub fn close_on_leave(
    inv: &mut PlayerInventory,
    level: &mut Level,
    spectator: bool,
    drops: &mut Vec<Drop>,
) {
    let who = Opener {
        spectator,
        infinite: false,
        disconnected: true,
        dead: false,
        enchantment_seed: 0,
        luck: 0.0,
    };
    close(inv, level, who, drops, None);
    drop_inventory_menu(inv, who, drops);
}

/// The carried stack and the crafting grid of the inventory menu drop.
pub(super) fn drop_inventory_menu(inv: &mut PlayerInventory, who: Opener, drops: &mut Vec<Drop>) {
    let carried = std::mem::take(&mut inv.menu.carried);
    give_back(inv, carried, who, drops);
    inv.craft_result = ItemStack::EMPTY;
    for i in 0..inv.craft.len() {
        let stack = inv.craft.get_mut(i).map(std::mem::take).unwrap_or_default();
        give_back(inv, stack, who, drops);
    }
}
