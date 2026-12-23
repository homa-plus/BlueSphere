//! Moved out of the parent module to keep it within the file size limit.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

/// Closes the open menu of a player about to leave, as [`drop_menus_on_leave`] would after the
/// quit event: Paper's close event comes first, and what its handlers change is saved.
pub(crate) fn close_menu_of_leaving(level: &mut Level, id: EntityId) {
    if soulshale_game::menu::open_container(level, id).is_some() {
        let drops = soulshale_game::menu::close_leaving(level, id);
        throw(level, id, drops);
    }
}

/// `Player.remove` for a player that leaves or a dead player that respawns: open menus close,
/// the carried stack and the crafting grid drop (`player.drop(stack, false)`).
pub(crate) fn drop_menus_on_leave(level: &mut Level, id: EntityId) {
    let Some(player) = level.entities.player_mut(id) else {
        return;
    };
    let spectator = player.unseen();
    let mut inv = std::mem::take(&mut player.inventory);
    let mut drops = Vec::new();
    soulshale_game::menu::close_on_leave(&mut inv, level, spectator, &mut drops);
    if let Some(player) = level.entities.player_mut(id) {
        player.inventory = inv;
    }
    throw(level, id, drops);
}

/// `player.drop(stack, false)` for each of `drops`.
fn throw(level: &mut Level, id: EntityId, drops: Vec<soulshale_game::inventory::Drop>) {
    let Some((pos, rot)) = level.entities.store.get(id).map(|e| (e.pos(), e.rot())) else {
        return;
    };
    let eye = soulshale_game::player::player_eye_height(&level.entities, id);
    let Some(player) = level.entities.player_mut(id) else {
        return;
    };
    // The entity's random, which the death drops (`Inventory.dropAll`) drew from before.
    let random = &mut player.survival.random;
    let throws: Vec<_> = drops
        .into_iter()
        .map(|drop| {
            let (from, velocity) =
                soulshale_game::player::throw_motion(pos, eye, rot.y_rot, rot.x_rot, random);
            (from, velocity, drop.stack)
        })
        .collect();
    for (from, velocity, stack) in throws {
        soulshale_game::block::spawn_item(level, from, stack, velocity, 40, None);
    }
}
