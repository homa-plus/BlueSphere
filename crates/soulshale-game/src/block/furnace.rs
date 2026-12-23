//! Furnaces, blast furnaces and smokers (`AbstractFurnaceBlockEntity`).
//!
//! Slot 0 is the input, 1 the fuel, 2 the result. The block entity ticks every tick
//! ([`server_tick`]): burning fuel counts down, a recipe for the input cooks while the furnace
//! burns, and the `lit` state follows. The experience of cooked items is kept per recipe until
//! a player takes the result or the furnace is removed.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_data::block::property::LIT;
use soulshale_data::item::ids as items;
use soulshale_nbt::{Compound, Tag};

use super::brewing::same_kind;
use crate::item::{self, ItemStack};
use crate::recipe::{CookingKind, Recipes};
use crate::state::level::Level;
use crate::state::level::block_entity::BlockEntity;

pub use crate::state::block::furnace::Furnace;

/// Paper's saved key of [`Furnace::cook_speed`].
pub const COOK_SPEED_KEY: &str = "Paper.CookSpeedMultiplier";

impl Furnace {
    /// An empty furnace of `kind`.
    pub fn new(kind: CookingKind) -> Furnace {
        Furnace {
            items: std::array::from_fn(|_| ItemStack::EMPTY),
            kind,
            lit_time_remaining: 0,
            lit_total_time: 0,
            cooking_timer: 0,
            cooking_total_time: 0,
            speed: 1.0,
            recipes_used: Vec::new(),
            custom_name: None,
            lock: None,
            cook_speed: 1.0,
        }
    }

    /// The menu's data slots (`dataAccess`).
    pub fn data(&self, index: usize) -> i32 {
        match index {
            0 => self.lit_time_remaining,
            1 => self.lit_total_time,
            2 => self.cooking_timer,
            3 => self.cooking_total_time,
            _ => 0,
        }
    }

    fn fast(&self) -> bool {
        matches!(self.kind, CookingKind::Blasting | CookingKind::Smoking)
    }

    /// `getTotalCookTime(recipe)`: the recipe's time divided by the fuel's speed, then by
    /// Paper's cook speed multiplier (0: it never finishes).
    fn total_cook_time(&self, cooking_time: i32) -> i32 {
        let time = if self.speed > 0.0 {
            (cooking_time as f32 / self.speed).ceil() as i32
        } else {
            cooking_time
        };
        if self.cook_speed > 0.0 {
            (f64::from(time) / self.cook_speed)
                .ceil()
                .min(f64::from(i32::MAX)) as i32
        } else {
            i32::MAX
        }
    }

    /// Sets Paper's cook speed multiplier; a running cooking keeps its progress ratio.
    pub fn set_cook_speed(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        multiplier: f64,
    ) {
        self.cook_speed = multiplier;
        if self.items[0].is_empty() {
            return;
        }
        if let Some(data) = game_data {
            let total = self.total_cook_time_for_input(&data.recipes);
            if self.cooking_total_time > 0 {
                let ratio = f64::from(self.cooking_timer) / f64::from(self.cooking_total_time);
                self.cooking_timer =
                    (ratio * f64::from(total)).ceil().min(f64::from(i32::MAX)) as i32;
            }
            self.cooking_total_time = total;
        }
    }

    /// `getTotalCookTime(level)`: of the recipe for the current input, 200 without one.
    fn total_cook_time_for_input(&self, recipes: &Recipes) -> i32 {
        recipes
            .cooking_for(self.kind, &self.items[0])
            .map_or(200, |r| self.total_cook_time(r.cooking_time))
    }

    /// `setItem(slot, stack)`: a new kind of input restarts the cooking.
    pub fn set_item(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        slot: usize,
        mut stack: ItemStack,
    ) {
        let Some(old) = self.items.get(slot) else {
            return;
        };
        let same = !stack.is_empty() && old.same_item_same_components(&stack);
        // `limitSize(getMaxStackSize(stack))`.
        let max = item::max_stack_size(&stack).min(99);
        if stack.count > max {
            stack.count = max;
        }
        if let Some(target) = self.items.get_mut(slot) {
            *target = stack;
        }
        if slot == 0
            && !same
            && let Some(data) = game_data
        {
            self.cooking_total_time = self.total_cook_time_for_input(&data.recipes);
            self.cooking_timer = 0;
        }
    }

    /// `canPlaceItem` (hoppers and the fuel slot).
    pub fn can_place_item(&self, slot: usize, stack: &ItemStack, recipes: &Recipes) -> bool {
        match slot {
            2 => false,
            1 => {
                recipes.has_cooking_fuel(stack)
                    || (item::item_id(stack) == items::BUCKET
                        && item::item_id(&self.items[1]) != items::BUCKET)
            }
            _ => true,
        }
    }

    /// Experience waiting in the furnace: `getRecipesToAwardAndPopExperience` with the level's
    /// random, one reward per used recipe (`createExperience`, each its own
    /// `ExperienceOrb.award`). Clears the counts.
    pub fn take_experience(
        &mut self,
        recipes: &Recipes,
        random: &mut dyn FnMut() -> f32,
        out: &mut Vec<i32>,
    ) {
        for (id, count) in std::mem::take(&mut self.recipes_used) {
            let Some(recipe) = recipes.cooking.iter().find(|r| r.id == id) else {
                continue;
            };
            out.push(experience_reward(count, recipe.experience, random));
        }
    }

    /// Loads the stored fields.
    pub fn load(&mut self, nbt: &Compound) {
        let int = |key: &str| {
            nbt.get(key)
                .and_then(Tag::as_i64)
                .and_then(|v| i32::try_from(v).ok())
        };
        self.lock = super::lock::load(nbt);
        self.custom_name = super::container::load_name(nbt);
        super::container::load_items(nbt, &mut self.items);
        self.cooking_timer = int("cooking_time_spent").unwrap_or(0);
        self.cooking_total_time = int("cooking_total_time").unwrap_or(0);
        self.lit_time_remaining = int("lit_time_remaining").unwrap_or(0);
        self.lit_total_time = int("lit_total_time").unwrap_or(0);
        self.speed = match nbt.get("speed_multiplier") {
            Some(Tag::Float(v)) => *v,
            _ => 1.0,
        };
        // Paper's key, kept and saved with the other foreign keys of the block entity.
        self.cook_speed = match nbt.get(COOK_SPEED_KEY) {
            Some(Tag::Double(v)) if (0.0..=200.0).contains(v) => *v,
            _ => 1.0,
        };
        self.recipes_used.clear();
        if let Some(Tag::Compound(used)) = nbt.get("RecipesUsed") {
            for (id, count) in used.iter() {
                if let Some(count) = count.as_i64().and_then(|v| i32::try_from(v).ok()) {
                    self.recipes_used.push((id.to_owned(), count));
                }
            }
        }
    }

    /// Saves the stored fields.
    pub fn save(&self, out: &mut Compound) {
        super::lock::save(&self.lock, out);
        super::container::save_name(&self.custom_name, out);
        out.insert("cooking_time_spent", Tag::Int(self.cooking_timer));
        out.insert("cooking_total_time", Tag::Int(self.cooking_total_time));
        out.insert("lit_time_remaining", Tag::Int(self.lit_time_remaining));
        out.insert("lit_total_time", Tag::Int(self.lit_total_time));
        out.insert("speed_multiplier", Tag::Float(self.speed));
        super::container::save_items_always(&self.items, out);
        let mut used = Compound::new();
        for (id, count) in &self.recipes_used {
            used.insert(id, Tag::Int(*count));
        }
        out.insert("RecipesUsed", Tag::Compound(used));
    }
}

/// `canBurn`: the result fits into the result slot.
fn can_burn(items: &[ItemStack; 3], result: &ItemStack) -> bool {
    let out = &items[2];
    if out.is_empty() {
        return true;
    }
    if !out.same_item_same_components(result) {
        return false;
    }
    out.count + result.count <= 99.min(item::max_stack_size(result))
}

/// The furnace at `pos` again after the handlers of an event, which may have removed it.
fn furnace_at(level: &mut Level, pos: BlockPos) -> Option<&mut Furnace> {
    match level.block_entities.get_mut_unchanged(pos)? {
        BlockEntity::Furnace(f) => Some(f),
        _ => None,
    }
}

/// `AbstractFurnaceBlockEntity.serverTick`.
pub fn server_tick(level: &mut Level, pos: BlockPos, state: BlockState) {
    let level_data = level.game_data_arc().cloned();
    let Some(data) = level_data.as_deref() else {
        return;
    };
    // Unlit, not cooking and missing input or fuel: the tick changes nothing. Read only, so
    // it does not count as a change (hoppers at the furnace sleep on).
    if let Some(BlockEntity::Furnace(f)) = level.block_entity(pos)
        && f.lit_time_remaining <= 0
        && f.cooking_timer <= 0
        && (f.items[0].is_empty() || f.items[1].is_empty())
    {
        return;
    }
    let recipes = &data.recipes;
    let burn_hooks = level.hooks_for(crate::hooks::EventKind::FurnaceBurn);
    let smelt_hooks = level.hooks_for(crate::hooks::EventKind::FurnaceSmelt);
    let start_hooks = level.hooks_for(crate::hooks::EventKind::FurnaceStartSmelt);
    // The timers are no slots: only a tick that changes the stacks (`changed`) counts as a
    // change for the hoppers at the furnace.
    let Some(mut furnace) = furnace_at(level, pos) else {
        return;
    };
    let mut changed = false;
    let was_lit = furnace.lit_time_remaining > 0;
    let mut is_lit = false;
    if was_lit {
        furnace.lit_time_remaining -= 1;
        is_lit = furnace.lit_time_remaining > 0;
    }
    let fuel = furnace.items[1].clone();
    let has_ingredient = !furnace.items[0].is_empty();
    let has_fuel = !fuel.is_empty();
    if is_lit || (has_fuel && has_ingredient) {
        if has_ingredient {
            if let Some(recipe) = recipes.cooking_for(furnace.kind, &furnace.items[0]) {
                let result = &recipe.result;
                // The input `recipe` is for, which the handlers of an event may replace.
                let input =
                    if burn_hooks.is_some() || start_hooks.is_some() || smelt_hooks.is_some() {
                        furnace.items[0].clone()
                    } else {
                        ItemStack::EMPTY
                    };
                let mut plugin_burn_time = None;
                let mut burns = !result.is_empty() && can_burn(&furnace.items, result);
                if burns
                    && !is_lit
                    && let Some(hooks) = &burn_hooks
                {
                    let time = recipes.fuel(&fuel, furnace.fast()).unwrap_or_default();
                    if time.burn_time > 0 {
                        plugin_burn_time =
                            burn_event(level, &**hooks, pos, state, &fuel, time.burn_time);
                        // As Paper: a cancelled burn ends the tick.
                        if plugin_burn_time.is_none() {
                            return;
                        }
                        let Some(f) = furnace_at(level, pos) else {
                            return;
                        };
                        furnace = f;
                        // A handler took the fuel out: nothing is left to burn.
                        burns = same_kind(&furnace.items[1], &fuel);
                    }
                }
                if burns {
                    if !is_lit {
                        let mut value = recipes.fuel(&fuel, furnace.fast()).unwrap_or_default();
                        if let Some(time) = plugin_burn_time {
                            value.burn_time = time;
                        }
                        light(furnace, &value, recipe.cooking_time);
                        if value.burn_time > 0 {
                            // `consumeFuel`.
                            is_lit = true;
                            changed = true;
                            furnace.items[1].shrink(1);
                            if let Some(r) = crate::recipe::crafting_remainder(fuel.item) {
                                let rest = ItemStack::new(r, 1);
                                if furnace.items[1].is_empty() {
                                    furnace.items[1] = rest;
                                } else {
                                    super::container::drop_item_stack(level, pos, rest);
                                    let Some(f) = furnace_at(level, pos) else {
                                        return;
                                    };
                                    furnace = f;
                                }
                            }
                        }
                    }
                    if is_lit {
                        // Bukkit's `FurnaceStartSmeltEvent` as an item starts cooking:
                        // plugins may change its total cook time.
                        if furnace.cooking_timer == 0
                            && let Some(hooks) = &start_hooks
                        {
                            let time = furnace.cooking_total_time;
                            let time = crate::inventory_events::cook_start(
                                &**hooks,
                                level,
                                crate::hooks::EventKind::FurnaceStartSmelt,
                                pos,
                                state,
                                &input,
                                &recipe.id,
                                time,
                            );
                            let Some(f) = furnace_at(level, pos) else {
                                return;
                            };
                            furnace = f;
                            furnace.cooking_total_time = time;
                        }
                        furnace.cooking_timer += 1;
                        if furnace.cooking_timer >= furnace.cooking_total_time {
                            furnace.cooking_timer = 0;
                            furnace.cooking_total_time =
                                furnace.total_cook_time(recipe.cooking_time);
                            finish(level, smelt_hooks.as_deref(), pos, state, &input, recipe);
                            changed = true;
                        }
                    } else {
                        furnace.cooking_timer = 0;
                    }
                } else {
                    furnace.cooking_timer = 0;
                }
            }
        } else {
            furnace.cooking_timer = 0;
        }
    } else if furnace.cooking_timer > 0 {
        furnace.cooking_timer =
            (furnace.cooking_timer - 2).clamp(0, furnace.cooking_total_time.max(0));
    }
    if was_lit != is_lit {
        changed = true;
        // The block as it is now: the handlers of an event may have changed it.
        let now = level.block(pos);
        if now.block() == state.block() {
            level.set_block_and_update(pos, now.set(LIT, is_lit));
        }
    }
    if changed {
        level.block_entities.mark_changed(pos);
        super::container::set_changed(level, pos);
    }
}

/// Lights the furnace with a fuel: an item already cooking keeps its share of the new cook time.
fn light(furnace: &mut Furnace, fuel: &crate::recipe::Fuel, cooking_time: i32) {
    furnace.lit_time_remaining = fuel.burn_time;
    furnace.lit_total_time = fuel.burn_time;
    furnace.speed = fuel.speed;
    if furnace.cooking_total_time > 0 && furnace.cooking_timer < furnace.cooking_total_time {
        let ratio = furnace.cooking_timer as f32 / furnace.cooking_total_time as f32;
        furnace.cooking_total_time = furnace.total_cook_time(cooking_time);
        furnace.cooking_timer = (ratio * furnace.cooking_total_time as f32).ceil() as i32;
    }
}

/// An item is done: [`burn`] of `recipe`. Plugins may cancel it or change its result (Bukkit's
/// `FurnaceSmeltEvent`); a cancelled item stays in the input. What the handlers left in the
/// furnace counts: without the `input`, or with no room for the result, nothing smelts.
fn finish(
    level: &mut Level,
    hooks: Option<&(dyn crate::hooks::GameHooks + Send)>,
    pos: BlockPos,
    state: BlockState,
    input: &ItemStack,
    recipe: &crate::recipe::Cooking,
) {
    let changed = match hooks {
        None => None,
        Some(hooks) => match smelt_event(level, hooks, pos, state, input, recipe) {
            None => return,
            result => result,
        },
    };
    let Some(furnace) = furnace_at(level, pos) else {
        return;
    };
    let result = changed.as_ref().unwrap_or(&recipe.result);
    if hooks.is_none()
        || same_kind(&furnace.items[0], input)
            && (result.is_empty() || can_burn(&furnace.items, result))
    {
        burn(furnace, result, &recipe.id);
    }
}

/// `AbstractFurnaceBlockEntity.burn`: one input becomes `result` (which fits) in the result
/// slot; the recipe counts for the experience.
fn burn(furnace: &mut Furnace, result: &ItemStack, recipe: &str) {
    let input_item = item::item_id(&furnace.items[0]);
    if furnace.items[2].is_empty() {
        furnace.items[2] = result.clone();
    } else {
        furnace.items[2].grow(result.count);
    }
    if input_item == items::WET_SPONGE && item::item_id(&furnace.items[1]) == items::BUCKET {
        furnace.items[1] = ItemStack::new(items::WATER_BUCKET.0, 1);
    }
    furnace.items[0].shrink(1);
    // `setRecipeUsed`.
    match furnace
        .recipes_used
        .iter_mut()
        .find(|(id, _)| *id == recipe)
    {
        Some((_, n)) => *n += 1,
        None => furnace.recipes_used.push((recipe.to_owned(), 1)),
    }
}

/// `FURNACE_BURN` before a furnace burns `fuel` for `burn_time` ticks: the burn time as
/// plugins change it, `None` when cancelled. The level is lent writable to the handlers.
fn burn_event(
    level: &mut Level,
    hooks: &dyn crate::hooks::GameHooks,
    pos: BlockPos,
    state: BlockState,
    fuel: &ItemStack,
    burn_time: i32,
) -> Option<i32> {
    /// The longest burn time a plugin may set (a day of game time).
    const MAX_BURN_TIME: i64 = 24_000;
    let mut ev = crate::hooks::Event {
        pos,
        state: Some(state),
        item: crate::hooks::item_snbt(fuel),
        value: i64::from(burn_time),
        ..crate::hooks::Event::new(crate::hooks::EventKind::FurnaceBurn)
    };
    hooks.event_level(&mut crate::hooks::LentLevel::of(level), &mut ev);
    if ev.cancelled {
        return None;
    }
    Some(i32::try_from(ev.value.clamp(0, MAX_BURN_TIME)).unwrap_or(0))
}

/// `FURNACE_SMELT` before a furnace turns `input` into the result of `recipe`: the result as plugins
/// change it, `None` when cancelled. The level is lent writable to the handlers.
fn smelt_event(
    level: &mut Level,
    hooks: &dyn crate::hooks::GameHooks,
    pos: BlockPos,
    state: BlockState,
    input: &ItemStack,
    recipe: &crate::recipe::Cooking,
) -> Option<ItemStack> {
    let mut ev = crate::hooks::Event {
        pos,
        state: Some(state),
        other_item: crate::hooks::item_snbt(input),
        item: crate::hooks::item_snbt(&recipe.result),
        key: recipe.id.clone(),
        ..crate::hooks::Event::new(crate::hooks::EventKind::FurnaceSmelt)
    };
    hooks.event_level(&mut crate::hooks::LentLevel::of(level), &mut ev);
    if ev.cancelled {
        return None;
    }
    let changed = ev.item_out.as_deref().and_then(crate::hooks::parse_item);
    Some(changed.unwrap_or_else(|| recipe.result.clone()))
}

/// The experience the furnace at `pos` gives when its result is taken or it is removed: one
/// reward per used recipe, each awarded on its own.
pub fn pop_experience(level: &mut Level, pos: BlockPos) -> Vec<i32> {
    let level_data = level.game_data_arc().cloned();
    let mut out = Vec::new();
    let Some(data) = level_data.as_deref() else {
        return out;
    };
    let mut furnace = match level.block_entity_mut(pos) {
        Some(BlockEntity::Furnace(f)) => std::mem::take(&mut f.recipes_used),
        _ => return out,
    };
    let mut f = Furnace::new(CookingKind::Smelting);
    f.recipes_used = std::mem::take(&mut furnace);
    let mut random = || level.random().next_float();
    f.take_experience(&data.recipes, &mut random, &mut out);
    out
}

/// `createExperience`'s reward: `floor(amount × value)`, one more by chance of the fraction.
fn experience_reward(count: i32, experience: f32, random: &mut dyn FnMut() -> f32) -> i32 {
    let value = count as f32 * experience;
    let mut reward = value.floor() as i32;
    let frac = value - value.floor();
    if frac != 0.0 && random() < frac {
        reward += 1;
    }
    reward
}

/// Paper's `BlockExpEvent`: the block at `pos` drops `xp` experience, `player` took its result
/// (0: no one).
pub(crate) fn block_exp_event(player: u128, pos: BlockPos, xp: i32) -> crate::hooks::Event {
    crate::hooks::Event {
        entity: player,
        pos,
        value: i64::from(xp),
        ..crate::hooks::Event::new(crate::hooks::EventKind::BlockExp)
    }
}

/// The experience the handlers of an event left.
pub(crate) fn event_experience(ev: &crate::hooks::Event) -> i32 {
    /// The most experience a plugin may give.
    const MAX_XP: i64 = 100_000;
    i32::try_from(ev.value.clamp(0, MAX_XP)).unwrap_or(0)
}

/// [`award_experience`] of the furnace that goes from `pos`, with Paper's `BlockExpEvent` of
/// each used recipe.
pub(crate) fn drop_experience(level: &mut Level, pos: BlockPos) {
    let at = center(pos);
    let Some(hooks) = level.hooks_for(crate::hooks::EventKind::BlockExp) else {
        award_experience(level, pos, at);
        return;
    };
    for reward in pop_experience(level, pos) {
        let mut ev = block_exp_event(0, pos, reward);
        hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
        level.award_experience(at, event_experience(&ev));
    }
}

/// `getRecipesToAwardAndPopExperience(level, at)`: per used recipe its reward (the level's
/// random) and then its orbs (`ExperienceOrb.award`), in turn.
pub fn award_experience(level: &mut Level, pos: BlockPos, at: Vec3) {
    let level_data = level.game_data_arc().cloned();
    let Some(data) = level_data.as_deref() else {
        return;
    };
    let used = match level.block_entity_mut(pos) {
        Some(BlockEntity::Furnace(f)) => std::mem::take(&mut f.recipes_used),
        _ => return,
    };
    for (id, count) in used {
        let Some(recipe) = data.recipes.cooking.iter().find(|r| r.id == id) else {
            continue;
        };
        let reward = experience_reward(count, recipe.experience, &mut || {
            level.random().next_float()
        });
        level.award_experience(at, reward);
    }
}

/// The centre of a block.
pub fn center(pos: BlockPos) -> Vec3 {
    Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    )
}
