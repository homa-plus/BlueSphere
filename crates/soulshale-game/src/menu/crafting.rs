//! The events of a craft while the click runs: of what is crafted ([`EventKind::ItemCrafted`],
//! Paper's `ItemCraftedEvent`) and of its statistic. What the craft itself does is in
//! [`crate::inventory::crafting`], the clicks on the player's own grid in
//! `crate::player::own_click`.

use std::sync::PoisonError;

use soulshale_gamedata::GameData;

use super::container::ContainerView;
use crate::advancements::award::Award;
use crate::hooks::acting::ActingMenu;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentMenu};
use crate::inventory::crafting::CraftingSlots;
use crate::item::ItemStack;
use crate::recipe::CraftingInput;
use crate::stats::{Stat, StatType};

/// Fires [`EventKind::ItemCrafted`] with `lent` (Paper's `ItemCraftedEvent`).
pub(crate) fn item_crafted<L: LentMenu>(
    hooks: &dyn GameHooks,
    player: u128,
    lent: &mut L,
    stack: &ItemStack,
) {
    if !hooks.wants(EventKind::ItemCrafted) {
        return;
    }
    let mut ev = Event {
        entity: player,
        item: crate::hooks::item_snbt(stack),
        ..Event::new(EventKind::ItemCrafted)
    };
    hooks.event_lent(HookWorld::NONE, &mut ev, player, lent);
}

/// [`CraftingSlots::award`] at once and with its event, as Paper fires it inside `awardStat`,
/// where a plugin listens and the player's statistics are lent; else `false`.
pub(crate) fn award_now<L: LentMenu + ActingMenu>(
    hooks: &dyn GameHooks,
    player: u128,
    lent: &mut L,
    item: u16,
    count: i32,
) -> bool {
    if !hooks.wants(EventKind::PlayerStatistic) {
        return false;
    }
    let Some(mut events) = with_stats(lent, |stats| {
        stats.award(Stat::of(StatType::Crafted, item), count);
        stats.prepare_new(true)
    })
    .flatten() else {
        return false;
    };
    crate::hooks::stat_events::fire_events(&mut events, player, |ev| {
        hooks.event_lent(HookWorld::NONE, ev, player, lent);
    });
    with_stats(lent, |stats| stats.apply_new(events));
    true
}

/// Runs `f` on the acting player's statistics in the level.
fn with_stats<R>(
    menu: &mut impl ActingMenu,
    f: impl FnOnce(&mut crate::stats::StatsCounter) -> R,
) -> Option<R> {
    let (level, _) = ActingMenu::world_mut(menu);
    let stats = level.entities.acting.as_deref_mut()?.stats.as_mut()?;
    Some(f(stats.get_mut().unwrap_or_else(PoisonError::into_inner)))
}

impl CraftingSlots for ContainerView<'_> {
    const WIDTH: usize = 3;

    fn remove_count(&mut self) -> &mut i32 {
        &mut self.menu.remove_count
    }

    fn recipe(&self, data: &GameData, input: &CraftingInput) -> Option<usize> {
        data.recipes
            .crafting_for_in(input, &|m| crate::map::info(self.level, m).map(|i| i.scale))
    }

    fn post_process(&mut self, taken: &mut ItemStack) {
        crate::map::on_crafted(self.level, taken);
    }

    fn announce(&mut self, _data: Option<&GameData>, stack: &ItemStack) {
        if let Some(hooks) = self.level.hooks_for(EventKind::ItemCrafted) {
            item_crafted(&*hooks, self.menu.player, self, stack);
        }
    }

    fn award(&mut self, item: u16, count: i32) {
        let fired = self
            .level
            .hooks_for(EventKind::PlayerStatistic)
            .is_some_and(|hooks| award_now(&*hooks, self.menu.player, self, item, count));
        if !fired {
            let stat = Stat::of(StatType::Crafted, item);
            self.inv.awards.push(Award::Stat(stat, count));
        }
    }
}
