//! Clicks on the player's own menu while plugins listen to the crafts of its 2x2 grid.

use soulshale_gamedata::GameData;

use super::acting::OwnMenu;
use crate::hooks::{EventKind, GameHooks};
use crate::inventory::crafting::{CraftingSlots, on_take, own_quick_move, own_remove};
use crate::inventory::{Crafted, Drop, PlayerInventory};
use crate::item::ItemStack;
use crate::menu::crafting::{award_now, item_crafted, unlock_now, unlocks_now};
use crate::slots::{self as menu, ClickContext, MenuSlots, MenuState};

/// A click on the player's own menu while plugins listen to its crafts: the events of the grid's
/// results and of what is crafted fire during the click.
pub(crate) struct OwnClick<'a> {
    menu: OwnMenu<'a>,
    hooks: &'a dyn GameHooks,
    player: u128,
    /// How many of the inventory's `result_updates` had their event.
    pub(crate) prepared: usize,
}

impl<'a> OwnClick<'a> {
    pub(crate) fn new(menu: OwnMenu<'a>, hooks: &'a dyn GameHooks, player: u128) -> Self {
        Self {
            menu,
            hooks,
            player,
            prepared: 0,
        }
    }

    /// Goes on with a click of which `prepared` results had their event.
    pub(crate) fn prepare_after(&mut self, prepared: usize) {
        self.prepared = prepared.min(self.menu.inventory.result_updates.len());
    }

    /// Whether plugins listen to what only [`OwnClick`] tells them in time.
    pub(crate) fn wanted(hooks: &dyn GameHooks) -> bool {
        hooks.wants(EventKind::ItemCrafted)
            || hooks.wants(EventKind::CraftPrepare)
            || hooks.wants(EventKind::RecipeDiscover)
    }

    /// Bukkit's `PrepareItemCraftEvent` of a result computed since the last one, also of what a
    /// handler of [`EventKind::ItemCrafted`] made of the grid.
    pub(crate) fn prepare(&mut self, data: Option<&GameData>) {
        if self.menu.inventory.result_updates.len() <= self.prepared {
            return;
        }
        let new = menu::craft_prepare_event_lent(
            data,
            self.hooks,
            self.player,
            &mut self.menu,
            0,
            |menu| {
                let inventory = &*menu.inventory;
                (&inventory.craft_result, (&inventory.craft[..], 2, 2))
            },
        );
        if let Some(new) = new {
            self.menu.inventory.set_craft_prepared(new);
        }
        self.prepared = self.menu.inventory.result_updates.len();
    }
}

impl CraftingSlots for OwnClick<'_> {
    const WIDTH: usize = 2;

    fn remove_count(&mut self) -> &mut i32 {
        &mut self.menu.inventory.remove_count
    }

    fn announce(&mut self, data: Option<&GameData>, stack: &ItemStack) {
        item_crafted(self.hooks, self.player, &mut self.menu, stack);
        // The result of what a handler put into the grid, before the click goes on.
        self.prepare(data);
    }

    fn award(&mut self, item: u16, count: i32) {
        if !award_now(self.hooks, self.player, &mut self.menu, item, count) {
            self.menu.inventory.award(item, count);
        }
    }

    fn tells_recipes(&self) -> bool {
        unlocks_now(self.hooks, &self.menu)
    }

    fn award_recipe(&mut self, data: &GameData, mut crafted: Crafted) {
        if let Some(id) = &crafted.recipe {
            crafted.unlocked = unlock_now(self.hooks, self.player, &mut self.menu, data, id);
        }
        self.menu.inventory.crafted.push(crafted);
        self.prepare(Some(data));
    }
}

/// The inventory menu's slots; what computes the grid's result asks the plugins at once.
impl MenuSlots for OwnClick<'_> {
    fn state(&mut self) -> &mut MenuState {
        self.menu.inventory.state()
    }

    fn state_ref(&self) -> &MenuState {
        self.menu.inventory.state_ref()
    }

    fn slot_count(&self) -> usize {
        self.menu.inventory.slot_count()
    }

    fn item(&self, slot: usize) -> &ItemStack {
        MenuSlots::item(&*self.menu.inventory, slot)
    }

    fn item_mut(&mut self, slot: usize) -> Option<&mut ItemStack> {
        self.menu.inventory.item_mut(slot)
    }

    fn set_item(&mut self, data: Option<&GameData>, slot: usize, stack: ItemStack) {
        self.menu.inventory.set_item(data, slot, stack);
        self.prepare(data);
    }

    fn inventory_slots_changed(&mut self, data: Option<&GameData>) {
        self.menu.inventory.inventory_slots_changed(data);
        self.prepare(data);
    }

    fn slot_contents_changed(&mut self, data: Option<&GameData>, slot: usize) {
        self.menu.inventory.slot_contents_changed(data, slot);
        self.prepare(data);
    }

    fn before_set_by_player(&mut self, slot: usize, stack: &ItemStack, previous: &ItemStack) {
        self.menu
            .inventory
            .before_set_by_player(slot, stack, previous);
    }

    fn may_place(&self, data: Option<&GameData>, slot: usize, stack: &ItemStack) -> bool {
        self.menu.inventory.may_place(data, slot, stack)
    }

    fn may_pickup(&self, data: Option<&GameData>, slot: usize) -> bool {
        self.menu.inventory.may_pickup(data, slot)
    }

    fn slot_max(&self, slot: usize) -> i32 {
        self.menu.inventory.slot_max(slot)
    }

    fn collects_from(&self, slot: usize) -> bool {
        self.menu.inventory.collects_from(slot)
    }

    fn result_container(&self, slot: usize) -> bool {
        self.menu.inventory.result_container(slot)
    }

    fn remove(&mut self, data: Option<&GameData>, slot: usize, amount: i32) -> ItemStack {
        let taken = own_remove(data, self.menu.inventory, slot, amount);
        self.prepare(data);
        taken
    }

    fn on_take(
        &mut self,
        data: Option<&GameData>,
        slot: usize,
        taken: &mut ItemStack,
        ctx: ClickContext,
        drops: &mut Vec<Drop>,
    ) {
        if slot == 0 {
            on_take(data, self, taken, ctx, drops);
        }
    }

    fn on_swap_craft(&mut self, slot: usize, count: i32) {
        self.menu.inventory.on_swap_craft(slot, count);
    }

    fn quick_move(
        &mut self,
        data: Option<&GameData>,
        index: usize,
        ctx: ClickContext,
        drops: &mut Vec<Drop>,
    ) -> ItemStack {
        own_quick_move(data, self, index, ctx, drops)
    }

    fn can_take_for_pick_all(&self, slot: usize) -> bool {
        self.menu.inventory.can_take_for_pick_all(slot)
    }

    fn inventory(&mut self) -> &mut PlayerInventory {
        self.menu.inventory
    }

    fn inventory_ref(&self) -> &PlayerInventory {
        self.menu.inventory
    }
}
