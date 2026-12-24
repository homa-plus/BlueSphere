//! A player's use of an item, for the plugin writes to its slots that wait in the world's queue
//! ([`soulshale_plugin_host::api::write_behind::WriteBehind::begin_use`]).

use soulshale_abi::Uuid;
use soulshale_game::hooks::{HookWorld, ItemUse};

use crate::Hooks;

/// The step `step` of an item use of `player`.
pub(super) fn step(hooks: &Hooks<'_>, player: u128, step: ItemUse<'_>) {
    let Some(slot) = hooks.slot.get() else {
        return;
    };
    let (queue, player) = (&slot.writes, Uuid::from_u128(player));
    match step {
        ItemUse::Starts => queue.begin_use(player),
        ItemUse::Moves => queue.end_use(player, None),
        ItemUse::Ends(world) => queue.end_use(player, Some(&hooks.view(world))),
        ItemUse::Settles(level, entities) => {
            if queue.is_pending() {
                let mut view = hooks.view(HookWorld {
                    level,
                    ..HookWorld::default()
                });
                view.lent_entities = Some(entities);
                view.behind = None;
                queue.apply_to_player(&mut view, player);
            }
        }
    }
}
