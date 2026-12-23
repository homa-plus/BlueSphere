//! What a player's packets drop, and the clicks that throw one stack after the other (Ctrl+Q on
//! a result that is made again): with plugins listening each stack falls before the next is
//! taken, as in Vanilla.

use soulshale_protocol::packets::play::serverbound::{ContainerClick, ContainerInput, Hand};

use super::Connection;
use crate::hooks::{EventKind, GameHooks};
use crate::inventory::ClickContext;
use crate::player::play::{PlayContext, Swing, throw_item_event, throw_motion};
use crate::slots::throw_on;
use crate::stats::{Stat, StatType, custom};

/// Whether plugins see when the stacks of the click `p` fall.
pub(super) fn in_steps(hooks: &dyn GameHooks, p: &ContainerClick) -> bool {
    let told = [
        EventKind::PlayerDropItem,
        EventKind::PlayerStatistic,
        EventKind::EntitySpawn,
    ];
    p.input == ContainerInput::Throw && p.button == 1 && told.iter().any(|&k| hooks.wants(k))
}

impl Connection {
    /// The stacks the handled packets dropped, with Bukkit's `PlayerDropItemEvent` and the drop
    /// statistics; `false` when the last one was cancelled.
    pub fn handle_drops(&mut self, play: &mut PlayContext<'_>) -> bool {
        self.drop_stacks(play, false)
    }

    /// [`Self::handle_drops`]; `in_click`: in the middle of a click, whose handlers change the
    /// open menu at once.
    fn drop_stacks(&mut self, play: &mut PlayContext<'_>, in_click: bool) -> bool {
        let drops = std::mem::take(play.drops);
        let hooks = play.hooks;
        let mut fell = true;
        for (i, mut drop) in drops.into_iter().enumerate() {
            fell = true;
            // Thrown from where the player was when its packet dropped it.
            let actor = self.drop_actor(&play.actor, i);
            // `LivingEntity.drop`: a stack to drop swings the main hand.
            if !drop.stack.is_empty() {
                play.swings.push((Hand::MainHand, Swing::Drop));
            }
            // Bukkit's `PlayerDropItemEvent` with the item entity before it joins the world, for
            // thrown stacks and for what the inventory had no room for.
            if !drop.stack.is_empty() && hooks.wants(EventKind::PlayerDropItem) {
                let thrown = drop.thrown;
                match throw_item_event(play, &actor, drop, in_click) {
                    Ok(stack) => {
                        fell = stack.is_some();
                        if let Some(stack) = stack.filter(|s| thrown && !s.is_empty()) {
                            play.award_stat(Stat::of(StatType::Dropped, stack.item), stack.count);
                            play.award_stat(custom::DROP, 1);
                        }
                        continue;
                    }
                    Err(back) => drop = back,
                }
            }
            // `ServerPlayer.drop` of a stack thrown from the hand.
            if drop.thrown
                && !drop.stack.is_empty()
                && let Some(stats) = play.stats.as_mut().map(std::cell::RefCell::get_mut)
            {
                stats.award(
                    Stat::of(StatType::Dropped, drop.stack.item),
                    drop.stack.count,
                );
                stats.award(custom::DROP, 1);
            }
            if !drop.stack.is_empty()
                && let Some(survival) = &mut play.survival
            {
                let (from, velocity) = throw_motion(
                    actor.pos,
                    actor.eye_height,
                    actor.y_rot,
                    actor.x_rot,
                    &mut survival.random,
                );
                let thrower = drop.thrown.then_some(actor.uuid);
                play.lend_level(|level| {
                    level.spawn_item(from, drop.stack, velocity, 40, thrower);
                });
            }
        }
        self.drop_poses.clear();
        fell
    }

    /// Drops the first stack of a click that stopped after it, then takes and drops the others
    /// with `next` (`false`: the click is over) until a plugin cancels one.
    pub(super) fn throw_rest(
        &mut self,
        play: &mut PlayContext<'_>,
        mut next: impl FnMut(&mut PlayContext<'_>) -> bool,
    ) {
        self.drop_stacks(play, true);
        while play.acting(&mut next) {
            if !self.drop_stacks(play, true) {
                break;
            }
        }
    }

    /// [`Self::throw_rest`] of the open menu `id`.
    pub(super) fn throw_rest_of_menu(&mut self, id: i32, play: &mut PlayContext<'_>) {
        self.throw_rest(play, |play| {
            // A handler may have closed the menu.
            if (play.inventory.container.as_ref()).is_none_or(|m| m.state.container_id != id) {
                return false;
            }
            let ctx = ClickContext {
                infinite: play.actor.game_mode == soulshale_config::GameMode::Creative,
            };
            let (data, pos) = (Some(play.data), play.actor.pos);
            let Some(level) = play.level.level_mut() else {
                return false;
            };
            let (inventory, drops) = (&mut *play.inventory, &mut *play.drops);
            crate::menu::container::with_view(inventory, level, pos, None, None, |view| {
                view.acting = view.level.entities.acting.is_some();
                throw_on(data, view, ctx, drops)
            })
            .unwrap_or(false)
        });
    }
}
