//! The loom (`LoomMenu`), cartography table (`CartographyTableMenu`), crafter (`CrafterMenu`)
//! and lectern (`LecternMenu`) menus.

use crate::hooks::{EventKind, codes};
use soulshale_base::BlockPos;
use soulshale_data::block::BlockKind;
use soulshale_data::item::ids as items;
use soulshale_protocol::codec::{Reader, write_varint};
use soulshale_protocol::components::ids as components;

use super::container::{ContainerView, MenuKind, Storage};
use super::{ClickContext, MenuSlots};
use crate::inventory::Drop;
use crate::inventory_events;
use crate::item::{self, ItemStack};
use crate::level::BlockEntity;
pub use soulshale_gamedata::banner::BannerPatterns;
pub use soulshale_item::components::dye_color;

/// The menu slot of a crafter's result: behind its grid and the player's slots.
const CRAFTER_RESULT: usize = 45;

/// `BannerBlockEntity.MAX_PATTERNS`.
const MAX_PATTERNS: usize = 6;

/// The patterns of the `provides_banner_patterns` component (patched or the item's default).
fn provided_patterns(
    data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
) -> Option<Vec<u32>> {
    let v =
        soulshale_item::item_nbt::effective_component(stack, components::PROVIDES_BANNER_PATTERNS)?;
    let patterns = &data?.banner_patterns;
    let mut r = Reader::new(&v);
    let n = r.varint().ok()?;
    if n == 0 {
        let tag = r.string(32767).ok()?;
        return Some(patterns.tags.get(tag).cloned().unwrap_or_default());
    }
    let mut ids = Vec::new();
    for _ in 1..n {
        ids.push(u32::try_from(r.varint().ok()?).ok()?);
    }
    Some(ids)
}

fn in_tag(
    data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    tag: soulshale_data::tags::ItemTag,
) -> bool {
    data.is_some_and(|d| d.tags.item(stack.item, tag))
}

/// `LoomMenu.isPatternItem`.
pub fn is_pattern_item(data: Option<&soulshale_gamedata::GameData>, stack: &ItemStack) -> bool {
    in_tag(data, stack, soulshale_data::tags::item::LOOM_PATTERNS)
        && provided_patterns(data, stack).is_some()
}

/// `LoomMenu.isDyeItem`.
pub fn is_dye_item(data: Option<&soulshale_gamedata::GameData>, stack: &ItemStack) -> bool {
    in_tag(data, stack, soulshale_data::tags::item::LOOM_DYES) && dye_color(stack).is_some()
}

/// `item instanceof BannerItem`.
pub fn is_banner_item(stack: &ItemStack) -> bool {
    item::item_id(stack)
        .block()
        .is_some_and(|b| b.info().kind == BlockKind::BannerBlock)
}

/// Number of layers of a `banner_patterns` value.
fn layer_count(value: Option<&[u8]>) -> usize {
    value
        .and_then(|v| Reader::new(v).varint().ok())
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

/// `BannerPatternLayers.Builder().addAll(layers).add(pattern, color)`.
pub fn add_layer(stack: &mut ItemStack, pattern: u32, color: i32) {
    let old = stack
        .component(components::BANNER_PATTERNS)
        .map(<[u8]>::to_vec);
    let (count, rest) = match &old {
        Some(v) => {
            let mut r = Reader::new(v);
            let n = r.varint().unwrap_or(0);
            (n, r.rest().to_vec())
        }
        None => (0, Vec::new()),
    };
    let mut out = Vec::with_capacity(rest.len() + 8);
    write_varint(&mut out, count.saturating_add(1));
    out.extend_from_slice(&rest);
    write_varint(
        &mut out,
        i32::try_from(pattern).unwrap_or(0).saturating_add(1),
    );
    write_varint(&mut out, color);
    stack.set_component(components::BANNER_PATTERNS, out.into_boxed_slice());
}

impl ContainerView<'_> {
    fn station_local(&self, i: usize) -> ItemStack {
        self.menu.local.get(i).cloned().unwrap_or_default()
    }

    fn station_set_local(&mut self, i: usize, stack: ItemStack) {
        if let Some(s) = self.menu.local.get_mut(i) {
            *s = stack;
        }
    }

    fn selected(&self) -> i32 {
        self.menu.data.first().copied().unwrap_or(-1)
    }

    fn set_selected(&mut self, value: i32) {
        if let Some(d) = self.menu.data.first_mut() {
            *d = value;
        }
    }

    /// `Slot.mayPlace` of the loom's and cartography table's inputs.
    pub(super) fn station_may_place(
        game_data: Option<&soulshale_gamedata::GameData>,
        kind: MenuKind,
        i: usize,
        stack: &ItemStack,
    ) -> bool {
        match (kind, i) {
            (MenuKind::Loom, 0) => is_banner_item(stack),
            (MenuKind::Loom, 1) => is_dye_item(game_data, stack),
            (MenuKind::Loom, 2) => is_pattern_item(game_data, stack),
            (MenuKind::CartographyTable, 0) => stack.component(components::MAP_ID).is_some(),
            (MenuKind::CartographyTable, 1) => {
                let id = item::item_id(stack);
                id == items::PAPER || id == items::MAP || id == items::GLASS_PANE
            }
            _ => false,
        }
    }

    // --- Loom ------------------------------------------------------------------------------

    /// `LoomMenu.getSelectablePatterns`.
    fn selectable_patterns(
        data: Option<&soulshale_gamedata::GameData>,
        pattern: &ItemStack,
    ) -> Vec<u32> {
        if pattern.is_empty() {
            return data
                .and_then(|d| {
                    d.banner_patterns
                        .tags
                        .get(soulshale_data::tags::banner_pattern::NO_ITEM_REQUIRED.name())
                        .cloned()
                })
                .unwrap_or_default();
        }
        provided_patterns(data, pattern).unwrap_or_default()
    }

    /// `LoomMenu.slotsChanged` with `PREPARE_RESULT`, which Paper fires only with a banner and
    /// a dye in the loom.
    pub(super) fn loom_changed(&mut self, game_data: Option<&soulshale_gamedata::GameData>) {
        if self.loom_update(game_data) {
            self.prepare_result();
        }
    }

    /// `LoomMenu.slotsChanged`: whether the loom holds a banner and a dye.
    fn loom_update(&mut self, game_data: Option<&soulshale_gamedata::GameData>) -> bool {
        let banner = self.station_local(0);
        let dye = self.station_local(1);
        let pattern = self.station_local(2);
        if banner.is_empty() || dye.is_empty() {
            self.station_set_local(3, ItemStack::EMPTY);
            self.menu.recipes.clear();
            self.set_selected(-1);
            return false;
        }
        let selected = self.selected();
        let valid = usize::try_from(selected).is_ok_and(|i| i < self.menu.recipes.len());
        let previous = std::mem::take(&mut self.menu.recipes);
        let patterns = Self::selectable_patterns(game_data, &pattern);
        self.menu.recipes = patterns
            .iter()
            .filter_map(|&p| usize::try_from(p).ok())
            .collect();
        let display = if patterns.len() == 1 {
            self.set_selected(0);
            patterns.first().copied()
        } else if !valid {
            self.set_selected(-1);
            None
        } else {
            let value = usize::try_from(selected)
                .ok()
                .and_then(|i| previous.get(i))
                .copied();
            if let Some(index) = value.and_then(|v| self.menu.recipes.iter().position(|&p| p == v))
            {
                self.set_selected(i32::try_from(index).unwrap_or(-1));
                value.and_then(|v| u32::try_from(v).ok())
            } else {
                self.set_selected(-1);
                None
            }
        };
        match display {
            Some(pattern) => {
                if layer_count(banner.component(components::BANNER_PATTERNS)) >= MAX_PATTERNS {
                    self.set_selected(-1);
                    self.station_set_local(3, ItemStack::EMPTY);
                } else {
                    self.loom_setup_result(pattern);
                }
            }
            None => self.station_set_local(3, ItemStack::EMPTY),
        }
        true
    }

    /// `LoomMenu.setupResultSlot`.
    fn loom_setup_result(&mut self, pattern: u32) {
        let banner = self.station_local(0);
        let dye = self.station_local(1);
        let mut result = ItemStack::EMPTY;
        if !banner.is_empty()
            && !dye.is_empty()
            && let Some(color) = dye_color(&dye)
        {
            result = banner.with_count(1);
            add_layer(&mut result, pattern, color);
        }
        if !item::matches(&result, &self.station_local(3)) {
            self.station_set_local(3, result);
        }
    }

    /// `LoomMenu.clickMenuButton`.
    pub(super) fn loom_button(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        id: i32,
    ) -> bool {
        if !usize::try_from(id).is_ok_and(|i| i < self.menu.recipes.len()) {
            return false;
        }
        let Some(id) = self.menu_select(game_data, id) else {
            return true;
        };
        let Some(&pattern) = usize::try_from(id)
            .ok()
            .and_then(|i| self.menu.recipes.get(i))
        else {
            return false;
        };
        self.set_selected(id);
        self.loom_setup_result(u32::try_from(pattern).unwrap_or(0));
        self.prepare_result();
        true
    }

    /// The loom result slot's `onTake`.
    pub(super) fn loom_take(&mut self, game_data: Option<&soulshale_gamedata::GameData>) {
        for i in 0..2 {
            let mut s = self.station_local(i);
            s.shrink(1);
            self.station_set_local(i, s);
        }
        if self.station_local(0).is_empty() || self.station_local(1).is_empty() {
            self.set_selected(-1);
        }
        self.loom_changed(game_data);
        self.take_sound("ui.loom.take_result");
    }

    /// What a grindstone at its place gives for a taken result: experience and its sound.
    pub(super) fn grindstone_reward(&mut self, game_data: Option<&soulshale_gamedata::GameData>) {
        let pos = self.menu.pos;
        let mut xp = super::workstation::grindstone_experience(game_data, self);
        if let Some(hooks) = self.level.hooks_for(crate::hooks::EventKind::BlockExp) {
            xp = super::crafting::block_exp(&*hooks, self, xp);
        }
        let at = crate::block::furnace::center(pos);
        let cause = crate::output::orb_cause(
            crate::hooks::codes::xp_orb_reason::GRINDSTONE,
            0,
            self.menu.player,
        );
        self.level.award_experience_by(at, xp, cause);
        self.level.level_event(None, 1042, pos, 0);
    }

    fn take_sound(&mut self, sound: &str) {
        if self.menu.placeless {
            return;
        }
        let time = self.level.game_time();
        if self.menu.last_sound != time {
            let pos = self.menu.pos;
            let sound = crate::block::sound_id(sound);
            self.level
                .play_block_sound(None, pos, sound, crate::output::SOUND_BLOCKS, 1.0, 1.0);
            self.menu.last_sound = time;
        }
    }

    /// `LoomMenu.quickMoveStack`.
    #[allow(
        clippy::comparison_chain,
        reason = "Vanilla's quickMoveStack branches, in Vanilla's order"
    )]
    pub(super) fn loom_quick_move(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        index: usize,
        ctx: ClickContext,
        drops: &mut Vec<Drop>,
    ) -> ItemStack {
        let original = self.item(index).clone();
        if original.is_empty() {
            return ItemStack::EMPTY;
        }
        let mut stack = original.clone();
        let moved = if index == 3 {
            super::move_to(game_data, self, &mut stack, 4, 40, true)
        } else if index > 3 {
            if is_banner_item(&stack) {
                super::move_to(game_data, self, &mut stack, 0, 1, false)
            } else if is_dye_item(game_data, &stack) {
                super::move_to(game_data, self, &mut stack, 1, 2, false)
            } else if is_pattern_item(game_data, &stack) {
                super::move_to(game_data, self, &mut stack, 2, 3, false)
            } else if index < 31 {
                super::move_to(game_data, self, &mut stack, 31, 40, false)
            } else {
                super::move_to(game_data, self, &mut stack, 4, 31, false)
            }
        } else {
            super::move_to(game_data, self, &mut stack, 4, 40, false)
        };
        if !moved {
            return ItemStack::EMPTY;
        }
        super::finish_quick_move(game_data, self, index, stack, &original, ctx, drops)
    }

    // --- Cartography table ---------------------------------------------------------------

    /// `CartographyTableMenu.slotsChanged` with `PREPARE_RESULT`.
    pub(super) fn cartography_changed(&mut self, game_data: Option<&soulshale_gamedata::GameData>) {
        self.cartography_update(game_data);
        self.prepare_result();
    }

    /// `CartographyTableMenu.slotsChanged`.
    fn cartography_update(&mut self, game_data: Option<&soulshale_gamedata::GameData>) {
        let map = self.station_local(0);
        let additional = self.station_local(1);
        let result = self.station_local(2);
        if !result.is_empty() && (map.is_empty() || additional.is_empty()) {
            self.station_set_local(2, ItemStack::EMPTY);
            return;
        }
        if map.is_empty() || additional.is_empty() {
            return;
        }
        // `setupResultSlot`.
        let Some(info) = crate::map::info(self.level, &map) else {
            return;
        };
        let extra = item::item_id(&additional);
        let extendable = in_tag(game_data, &map, soulshale_data::tags::item::EXTENDABLE_MAPS);
        let new = if extra == items::PAPER && extendable && !info.locked && info.scale < 4 {
            let mut r = map.with_count(1);
            crate::map::set_post_processing(&mut r, crate::map::PostProcessing::Scale);
            r
        } else if extra == items::GLASS_PANE && !info.locked {
            let mut r = map.with_count(1);
            crate::map::set_post_processing(&mut r, crate::map::PostProcessing::Lock);
            r
        } else if extra == items::MAP {
            map.with_count(2)
        } else {
            self.station_set_local(2, ItemStack::EMPTY);
            return;
        };
        if !item::matches(&new, &result) {
            self.station_set_local(2, new);
        }
    }

    /// The cartography result slot's `onTake`: the inputs shrink, the map is post-processed.
    pub(super) fn cartography_take(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        taken: &mut ItemStack,
    ) {
        for i in 0..2 {
            let mut s = self.station_local(i);
            s.shrink(1);
            self.station_set_local(i, s);
        }
        self.cartography_changed(game_data);
        crate::map::on_crafted(self.level, taken);
        self.take_sound("ui.cartography_table.take_result");
    }

    /// `CartographyTableMenu.quickMoveStack`.
    #[allow(
        clippy::comparison_chain,
        reason = "Vanilla's quickMoveStack branches, in Vanilla's order"
    )]
    pub(super) fn cartography_quick_move(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        index: usize,
        ctx: ClickContext,
        drops: &mut Vec<Drop>,
    ) -> ItemStack {
        let original = self.item(index).clone();
        if original.is_empty() {
            return ItemStack::EMPTY;
        }
        let mut stack = original.clone();
        let moved = if index == 2 {
            crate::map::on_crafted(self.level, &mut stack);
            super::move_to(game_data, self, &mut stack, 3, 39, true)
        } else if index > 2 {
            let id = item::item_id(&stack);
            if stack.component(components::MAP_ID).is_some() {
                super::move_to(game_data, self, &mut stack, 0, 1, false)
            } else if id != items::PAPER && id != items::MAP && id != items::GLASS_PANE {
                if index < 30 {
                    super::move_to(game_data, self, &mut stack, 30, 39, false)
                } else {
                    super::move_to(game_data, self, &mut stack, 3, 30, false)
                }
            } else {
                super::move_to(game_data, self, &mut stack, 1, 2, false)
            }
        } else {
            super::move_to(game_data, self, &mut stack, 3, 39, false)
        };
        if !moved {
            return ItemStack::EMPTY;
        }
        super::finish_quick_move(game_data, self, index, stack, &original, ctx, drops)
    }

    // --- Crafter ---------------------------------------------------------------------------

    /// `CrafterSlot.mayPlace`'s disabled check.
    pub(super) fn crafter_disabled(&self, i: usize) -> bool {
        match self.menu.storage {
            Storage::Block(pos) => match self.level.block_entity(pos) {
                Some(BlockEntity::Crafter(c)) => c.is_disabled(i),
                _ => false,
            },
            Storage::Local => self.menu.data.get(i) == Some(&1),
            _ => false,
        }
    }

    /// The grid of the crafter's menu.
    fn crafter_items(&self) -> Option<&[ItemStack]> {
        match self.menu.storage {
            Storage::Block(pos) => match self.level.block_entity(pos) {
                Some(BlockEntity::Crafter(c)) => Some(&c.items[..]),
                _ => None,
            },
            Storage::Local if self.menu.local.len() == 9 => Some(&self.menu.local[..]),
            _ => None,
        }
    }

    /// What a crafter makes of `items`.
    fn crafter_result(
        &self,
        data: Option<&soulshale_gamedata::GameData>,
        items: &[ItemStack],
    ) -> ItemStack {
        let input = crate::recipe::CraftingInput::of(3, 3, items);
        data.and_then(|d| {
            d.recipes
                .crafting_for_in(&input, &|m| {
                    crate::map::info(self.level, m).map(|i| i.scale)
                })
                .map(|r| d.recipes.assemble(data, r, &input))
        })
        .unwrap_or_default()
    }

    /// The hooks a crafter's menu asks at every `refreshRecipeResult` (Bukkit's
    /// `PrepareItemCraftEvent`).
    fn crafter_hooks(&self) -> Option<std::sync::Arc<dyn crate::hooks::GameHooks + Send>> {
        if !self.menu.plugin && !matches!(self.menu.storage, Storage::Block(_)) {
            return None;
        }
        self.level.hooks_for(crate::hooks::EventKind::CraftPrepare)
    }

    /// The result slot's stack: a plugin menu's `local` slots are its grid.
    pub(super) fn crafter_result_mut(&mut self) -> Option<&mut ItemStack> {
        if self.menu.plugin {
            Some(&mut self.menu.preview)
        } else {
            self.menu.local.first_mut()
        }
    }

    /// The constructor of `CrafterMenu`: the result, then every filled slot as a changed one
    /// (`addSlotListener` broadcasts). Without listening plugins the result alone.
    pub(super) fn crafter_built(&mut self) {
        if let Some(hooks) = self.crafter_hooks() {
            let opening = codes::craft_prepare::OPENING;
            self.crafter_prepare(&*hooks, opening);
            self.menu.crafter_seen = vec![ItemStack::EMPTY; self.menu.slot_count()];
            self.crafter_ask(&*hooks, opening);
        }
    }

    /// `CrafterMenu.slotChanged` of every slot that changed since the last time, in slot
    /// order: each refreshes the result, which plugins see and may change.
    pub(super) fn crafter_slots_changed(&mut self) {
        if self.menu.preparing {
            return;
        }
        let Some(hooks) = self.crafter_hooks() else {
            self.menu.crafter_seen.clear();
            return;
        };
        let slots = self.menu.slot_count();
        if self.menu.crafter_seen.len() != slots {
            // Plugins listen since the menu is open.
            self.menu.crafter_seen = (0..slots).map(|i| self.item(i).clone()).collect();
            return;
        }
        self.crafter_ask(&*hooks, 0);
    }

    /// `triggerSlotListeners`: [`Self::crafter_prepare`] once for every slot that changed.
    fn crafter_ask(&mut self, hooks: &dyn crate::hooks::GameHooks, flags: u32) {
        for slot in 0..self.menu.slot_count() {
            let now = self.item(slot);
            let Some(seen) = self.menu.crafter_seen.get(slot) else {
                break;
            };
            if crate::item::matches(seen, now) {
                continue;
            }
            let now = now.clone();
            if let Some(seen) = self.menu.crafter_seen.get_mut(slot) {
                *seen = now;
            }
            self.crafter_prepare(hooks, flags);
        }
    }

    /// `CrafterMenu.refreshRecipeResult` with listening plugins: the result of the grid as it
    /// is now, as their handlers leave it. They get the menu lent and may change it.
    fn crafter_prepare(&mut self, hooks: &dyn crate::hooks::GameHooks, flags: u32) {
        let data = self.level.game_data_arc().cloned();
        let Some(result) = self
            .crafter_items()
            .map(|items| self.crafter_result(data.as_deref(), items))
        else {
            return;
        };
        if let Some(slot) = self.crafter_result_mut() {
            *slot = result;
        }
        self.menu.crafter_grid.clear();
        let shared = self.menu.shared.is_some().then(|| self.menu.local.clone());
        self.menu.preparing = true;
        let player = self.menu.player;
        let flags = flags | codes::craft_prepare::CRAFTER;
        let data = data.as_deref();
        let new = super::craft_prepare_event_lent(data, hooks, player, self, flags, |view| {
            (
                view.item(CRAFTER_RESULT),
                (view.crafter_items().unwrap_or_default(), 3, 3),
            )
        });
        self.menu.preparing = false;
        if let Some(before) = shared {
            super::container::plugin::settle(self.menu, &before);
        }
        if let (Some(new), Some(slot)) = (new, self.crafter_result_mut()) {
            *slot = new;
        }
    }

    /// `CrafterMenu.refreshRecipeResult` when the grid changed. While plugins listen, the
    /// next broadcast does it ([`Self::crafter_slots_changed`]).
    pub(super) fn crafter_changed(&mut self, data: Option<&soulshale_gamedata::GameData>) {
        if self.crafter_hooks().is_some() {
            return;
        }
        let Some(items) = self.crafter_items() else {
            return;
        };
        if self.menu.crafter_grid.as_slice() == items {
            return;
        }
        let items = items.to_vec();
        let result = self.crafter_result(data, &items);
        self.menu.crafter_grid = items;
        if let Some(slot) = self.crafter_result_mut() {
            *slot = result;
        }
    }

    /// `handleContainerSlotStateChanged`: a crafter slot is enabled or disabled.
    pub fn crafter_slot_state(&mut self, slot: i32, enabled: bool) {
        if self.menu.kind == MenuKind::Crafter
            && self.menu.storage == Storage::Local
            && let Ok(i) = usize::try_from(slot)
            && self.menu.local.get(i).is_some_and(ItemStack::is_empty)
            && let Some(value) = self.menu.data.get_mut(i)
        {
            *value = i32::from(!enabled);
            return;
        }
        let (MenuKind::Crafter, Storage::Block(pos)) = (self.menu.kind, self.menu.storage) else {
            return;
        };
        let Ok(slot) = usize::try_from(slot) else {
            return;
        };
        let changed = match self.level.block_entity_mut(pos) {
            Some(BlockEntity::Crafter(c)) => c.set_slot_state(slot, enabled),
            _ => false,
        };
        if changed {
            crate::block::container::set_changed(self.level, pos);
            self.level.block_entities.touch(pos.chunk());
        }
    }

    // --- Lectern ---------------------------------------------------------------------------

    /// `LecternMenu.clickMenuButton`.
    pub(super) fn lectern_button(&mut self, id: i32, drops: &mut Vec<Drop>) -> bool {
        if self.menu.storage == Storage::Local {
            return self.shared_lectern_button(id, drops);
        }
        let Storage::Block(pos) = self.menu.storage else {
            return false;
        };
        let page = |view: &Self| match view.level.block_entity(pos) {
            Some(BlockEntity::Lectern(l)) => l.page,
            _ => 0,
        };
        match id {
            100.. => {
                crate::block::lectern::set_page(self.level, pos, id - 100);
                true
            }
            1 | 2 => {
                let p = page(self);
                let new = if id == 1 { p - 1 } else { p + 1 };
                // Paper's `PlayerLecternPageChangeEvent`: plugins may cancel the turn or
                // change the new page.
                let Some(new) = self.lectern_event(EventKind::LecternPage, pos, p, new) else {
                    return false;
                };
                crate::block::lectern::set_page(self.level, pos, new);
                true
            }
            3 => {
                if !self.menu.may_build {
                    return false;
                }
                // Bukkit's `PlayerTakeLecternBookEvent`: a cancelled book stays.
                let p = page(self);
                if self
                    .lectern_event(EventKind::LecternTake, pos, p, p)
                    .is_none()
                {
                    return false;
                }
                // The book as the handlers left it, none when they took it or the lectern.
                let mut book = crate::block::lectern::remove_book(self.level, pos);
                crate::block::container::set_changed(self.level, pos);
                if !book.is_empty() && !self.inv.add(None, &mut book, false) {
                    drops.push(Drop {
                        stack: book,
                        thrown: false,
                    });
                }
                true
            }
            _ => false,
        }
    }

    /// [`Self::lectern_button`] of a menu over a plugin container. The handlers run without its
    /// lock: the book is the one it holds after them.
    fn shared_lectern_button(&mut self, id: i32, drops: &mut Vec<Drop>) -> bool {
        let Some(shared) = self.menu.shared.clone() else {
            return false;
        };
        if shared.version() != self.menu.shared_version || self.item(0).is_empty() {
            return false;
        }
        let page = self.menu.data.first().copied().unwrap_or(0);
        let (kind, new) = match id {
            1 => (Some(EventKind::LecternPage), page.saturating_sub(1)),
            2 => (Some(EventKind::LecternPage), page.saturating_add(1)),
            3 if self.menu.may_build => (Some(EventKind::LecternTake), page),
            100.. => (None, id - 100),
            _ => return false,
        };
        let mut turned = Some(new);
        if let Some(kind) = kind {
            let before = self.menu.local.clone();
            turned = self.lectern_event(kind, self.menu.pos, page, new);
            super::container::plugin::settle(self.menu, &before);
        }
        let Some(new) = turned else {
            return false;
        };
        if id != 3 {
            let last = crate::block::lectern::page_count(self.item(0)) - 1;
            if let Some(page) = self.menu.data.first_mut() {
                *page = new.clamp(0, last.max(0));
            }
            return true;
        }
        // None when the handlers took it.
        let mut taken = super::container::plugin::locked(self, true, |view| {
            view.menu
                .local
                .first_mut()
                .map(std::mem::take)
                .unwrap_or_default()
        });
        if taken.is_empty() {
            return true;
        }
        if !self.inv.add(None, &mut taken, false) || !taken.is_empty() {
            drops.push(Drop {
                stack: taken,
                thrown: false,
            });
        }
        true
    }

    /// A lectern event (`kind`) of this menu's player at the lectern `pos` on `page`, turning
    /// to `new_page`: the new page, `None` when cancelled or when the handlers, which may change
    /// the lectern and the inventory at once, left another block entity there.
    fn lectern_event(
        &mut self,
        kind: crate::hooks::EventKind,
        pos: BlockPos,
        page: i32,
        new_page: i32,
    ) -> Option<i32> {
        let Some(hooks) = self.level.hooks_for(kind) else {
            return Some(new_page);
        };
        let book = match (self.menu.storage, self.level.block_entity(pos)) {
            (Storage::Local, _) => self.item(0).clone(),
            (_, Some(BlockEntity::Lectern(l))) => l.book.clone(),
            _ => ItemStack::EMPTY,
        };
        let before = self.level.block_entity_identity(pos);
        let player = self.menu.player;
        let (new, _) = inventory_events::lectern(
            |ev| hooks.event_lent(crate::hooks::HookWorld::NONE, ev, player, self),
            kind,
            player,
            pos,
            &book,
            (page, new_page),
        )?;
        let same =
            self.menu.storage == Storage::Local || self.level.block_entity_identity(pos) == before;
        same.then_some(new)
    }
}
