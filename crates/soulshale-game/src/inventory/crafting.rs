//! Taking the result of a crafting grid (`ResultSlot`), the crafting table's and the player's
//! own: the ingredients used up, the statistic and recipe of every craft. The events of a craft
//! are in `menu::crafting`.
//!
//! A handler may change the menu and the inventory in the middle of a click, so every step reads
//! the slots as they are then and none writes a stack back that the handler has replaced.

use soulshale_gamedata::GameData;

use super::{Crafted, Drop, PlayerInventory};
use crate::item::{self, EquipmentSlot, ItemStack};
use crate::recipe::CraftingInput;
use crate::slots::{self as menu, ClickContext, MenuSlots};
use crate::state::advancements::award::Award;
use crate::stats::{Stat, StatType};

/// A menu with a crafting result in slot 0 and its grid in the slots after it.
pub(crate) trait CraftingSlots: MenuSlots {
    /// The width of the (square) grid.
    const WIDTH: usize;
    /// `ResultSlot.removeCount`.
    fn remove_count(&mut self) -> &mut i32;
    /// The recipe `input` makes.
    fn recipe(&self, data: &GameData, input: &CraftingInput) -> Option<usize> {
        data.recipes.crafting_for(input)
    }
    /// `Item.onCraftedPostProcess`.
    fn post_process(&mut self, _taken: &mut ItemStack) {}
    /// Tells the plugins that `stack` was crafted.
    fn announce(&mut self, _data: Option<&GameData>, _stack: &ItemStack) {}
    /// `awardStat` of `count` crafted `item`s.
    fn award(&mut self, item: u16, count: i32) {
        let stat = Stat::of(StatType::Crafted, item);
        self.inventory().awards.push(Award::Stat(stat, count));
    }
    /// Whether [`Self::award_recipe`] tells the plugins at once.
    fn tells_recipes(&self) -> bool {
        false
    }
    /// `RecipeCraftingHolder.awardUsedRecipes` of one craft.
    fn award_recipe(&mut self, _data: &GameData, crafted: Crafted) {
        self.inventory().crafted.push(crafted);
    }
}

/// What a grid makes: its stacks, the part of it with items and the recipe.
type Used = (Vec<ItemStack>, CraftingInput, Option<usize>);

fn used<S: CraftingSlots>(data: &GameData, s: &S) -> Used {
    let grid: Vec<ItemStack> = (1..=S::WIDTH * S::WIDTH)
        .map(|slot| s.item(slot).clone())
        .collect();
    let input = CraftingInput::of(S::WIDTH, S::WIDTH, &grid);
    let recipe = s.recipe(data, &input);
    (grid, input, recipe)
}

fn award_used<S: CraftingSlots>(data: &GameData, s: &mut S, (grid, _, recipe): &Used) {
    let recipe = recipe.and_then(|i| data.recipes.crafting.get(i));
    let crafted = Crafted {
        recipe: recipe.map(|r| r.id.clone()),
        ingredients: grid.clone(),
        unlocked: None,
    };
    s.award_recipe(data, crafted);
}

/// The statistic part of `ResultSlot.checkTakeAchievements`.
fn count_removed<S: CraftingSlots>(s: &mut S, item: u16) {
    let count = std::mem::take(s.remove_count());
    if count > 0 && item != 0 {
        s.award(item, count);
    }
}

/// `ResultSlot.onTake`: one of every ingredient is used up; remainders stay in the grid or go to
/// the inventory.
pub(crate) fn on_take<S: CraftingSlots>(
    data: Option<&GameData>,
    s: &mut S,
    taken: &mut ItemStack,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) {
    craft(data, s, taken, true, ctx, drops);
}

/// [`on_take`]; `award`: the recipe is still to award.
fn craft<S: CraftingSlots>(
    data: Option<&GameData>,
    s: &mut S,
    taken: &mut ItemStack,
    award: bool,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) {
    if !taken.is_empty() {
        s.announce(data, taken);
    }
    s.post_process(taken);
    count_removed(s, taken.item);
    let Some(data) = data else {
        return;
    };
    let mut grid = used(data, s);
    if award {
        award_used(data, s, &grid);
        if s.tells_recipes() {
            // The handlers may have changed the grid.
            grid = used(data, s);
        }
    }
    let (_, input, recipe) = grid;
    let remaining = data.recipes.remainders(recipe, &input);
    for y in 0..input.height {
        for x in 0..input.width {
            let slot = 1 + x + input.left + (y + input.top) * S::WIDTH;
            let replacement = remaining
                .get(x + y * input.width)
                .cloned()
                .unwrap_or_default();
            take_ingredient(Some(data), s, slot, replacement, ctx, drops);
        }
    }
}

/// One cell of `ResultSlot.onTake`: removes one item from crafting slot `slot` of `s` and puts
/// the recipe's remainder for it back into the grid, the inventory or the world.
fn take_ingredient<S: MenuSlots>(
    data: Option<&GameData>,
    s: &mut S,
    slot: usize,
    mut replacement: ItemStack,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) {
    if !s.item(slot).is_empty() {
        s.remove(data, slot, 1);
    }
    if replacement.is_empty() {
        return;
    }
    let current = s.item(slot).clone();
    if current.is_empty() {
        s.set_item(data, slot, replacement);
    } else if current.same_item_same_components(&replacement) {
        replacement.grow(current.count);
        s.set_item(data, slot, replacement);
    } else if !s.inventory().add(None, &mut replacement, ctx.infinite) || !replacement.is_empty() {
        drops.push(Drop {
            stack: replacement,
            thrown: false,
        });
    }
}

/// The end of a `quickMoveStack` of the result once a part of `original` moved and `rest` stays:
/// `onQuickCraft`, then `onTake` with the rest, which is dropped.
pub(crate) fn moved<S: CraftingSlots>(
    data: Option<&GameData>,
    s: &mut S,
    mut rest: ItemStack,
    original: &ItemStack,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) -> ItemStack {
    // Vanilla moved the items out of the slot's own stack.
    if let Some(slot) = s.item_mut(0) {
        *slot = rest.clone();
    }
    *s.remove_count() += original.count - rest.count;
    count_removed(s, original.item);
    let award = data.filter(|_| s.tells_recipes());
    if let Some(data) = award {
        let grid = used(data, s);
        award_used(data, s, &grid);
    }
    s.announce(data, original);
    if rest.is_empty() {
        menu::set_by_player(data, s, 0, ItemStack::EMPTY);
    } else {
        s.set_changed(data, 0);
    }
    craft(data, s, &mut rest, award.is_none(), ctx, drops);
    s.set_changed(data, 0);
    if !rest.is_empty() {
        // `player.drop(stack, false)`: what did not fit of the crafted stack.
        drops.push(Drop {
            stack: rest,
            thrown: false,
        });
    }
    original.clone()
}

/// `Slot.remove` of the inventory menu, whose result counts what was asked for
/// (`ResultSlot.remove`) and always hands out its whole stack.
pub(crate) fn own_remove(
    data: Option<&GameData>,
    inventory: &mut PlayerInventory,
    slot: usize,
    amount: i32,
) -> ItemStack {
    let amount = if slot == 0 {
        inventory.remove_count += amount.min(inventory.craft_result.count);
        i32::MAX
    } else {
        amount
    };
    let taken = inventory
        .item_mut(slot)
        .map(|s| s.split(amount))
        .unwrap_or_default();
    if !taken.is_empty() {
        inventory.slot_contents_changed(data, slot);
    }
    taken
}

/// `InventoryMenu.quickMoveStack`.
pub(crate) fn own_quick_move<S: CraftingSlots>(
    data: Option<&GameData>,
    s: &mut S,
    index: usize,
    ctx: ClickContext,
    drops: &mut Vec<Drop>,
) -> ItemStack {
    let original = s.item(index).clone();
    if original.is_empty() {
        return ItemStack::EMPTY;
    }
    let mut stack = original.clone();
    if index == 0 {
        if !menu::move_to(data, s, &mut stack, 9, 45, true) {
            return ItemStack::EMPTY;
        }
        return moved(data, s, stack, &original, ctx, drops);
    }
    let eq = item::equipment_slot(&original);
    let armor_dest = match eq {
        EquipmentSlot::Head => Some(5),
        EquipmentSlot::Chest => Some(6),
        EquipmentSlot::Legs => Some(7),
        EquipmentSlot::Feet => Some(8),
        _ => None,
    };
    let moved = if (1..9).contains(&index) {
        menu::move_to(data, s, &mut stack, 9, 45, false)
    } else if let Some(pos) = armor_dest.filter(|&p| s.item(p).is_empty()) {
        menu::move_to(data, s, &mut stack, pos, pos + 1, false)
    } else if eq == EquipmentSlot::OffHand && s.item(45).is_empty() {
        menu::move_to(data, s, &mut stack, 45, 46, false)
    } else if (9..36).contains(&index) {
        menu::move_to(data, s, &mut stack, 36, 45, false)
    } else if (36..45).contains(&index) {
        menu::move_to(data, s, &mut stack, 9, 36, false)
    } else {
        menu::move_to(data, s, &mut stack, 9, 45, false)
    };
    if !moved {
        return ItemStack::EMPTY;
    }
    menu::finish_quick_move(data, s, index, stack, &original, ctx, drops)
}

impl CraftingSlots for PlayerInventory {
    const WIDTH: usize = 2;

    fn remove_count(&mut self) -> &mut i32 {
        &mut self.remove_count
    }
}
