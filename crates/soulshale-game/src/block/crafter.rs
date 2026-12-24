//! Crafters (`CrafterBlock`, `CrafterBlockEntity`): a 3×3 grid with slots that can be
//! disabled; a redstone pulse crafts one result and ejects it in front.

use soulshale_base::{BlockPos, Direction};
use soulshale_block::StateExt;
use soulshale_data::block::property::{CRAFTING, ORIENTATION, TRIGGERED};
use soulshale_data::block::values::FrontAndTop;
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_nbt::{Compound, Tag};

use super::BlockBehaviour;
use super::container::ContainerRef;
use crate::hooks::EventKind;
use crate::item::{self, ItemStack};
use crate::recipe::CraftingInput;
use crate::state::level::Level;
use crate::state::level::block_entity::BlockEntity;

pub use crate::state::block::crafter::Crafter;
use crate::state::block::loot::Loot;

impl Default for Crafter {
    fn default() -> Self {
        Crafter {
            items: vec![ItemStack::EMPTY; 9].into_boxed_slice(),
            disabled: [false; 9],
            triggered: false,
            crafting_ticks: 0,
            custom_name: None,
            loot: None,
            lock: None,
        }
    }
}

impl Crafter {
    /// `loadAdditional`.
    pub fn load(&mut self, nbt: &Compound) {
        self.lock = super::lock::load(nbt);
        self.custom_name = super::container::load_name(nbt);
        self.crafting_ticks = int(nbt, "crafting_ticks_remaining").unwrap_or(0);
        self.items.iter_mut().for_each(|s| *s = ItemStack::EMPTY);
        self.loot = Loot::load(nbt);
        // Also next to a table, like Paper (`super::chest_loot::load`).
        super::container::load_items(nbt, &mut self.items);
        self.disabled = [false; 9];
        if let Some(Tag::IntArray(slots)) = nbt.get("disabled_slots") {
            for &slot in slots {
                if let Ok(slot) = usize::try_from(slot)
                    && self.can_be_disabled(slot)
                    && let Some(d) = self.disabled.get_mut(slot)
                {
                    *d = true;
                }
            }
        }
        self.triggered = int(nbt, "triggered").unwrap_or(0) == 1;
    }

    /// `saveAdditional`.
    pub fn save(&self, out: &mut Compound) {
        super::lock::save(&self.lock, out);
        super::container::save_name(&self.custom_name, out);
        out.insert("crafting_ticks_remaining", Tag::Int(self.crafting_ticks));
        if Loot::save(self.loot.as_deref(), out) {
            super::container::save_items(&self.items, out);
        } else {
            super::container::save_items_always(&self.items, out);
        }
        let disabled: Vec<i32> = (0..9)
            .filter(|&i| self.is_disabled(i))
            .filter_map(|i| i32::try_from(i).ok())
            .collect();
        out.insert("disabled_slots", Tag::IntArray(disabled));
        out.insert("triggered", Tag::Int(i32::from(self.triggered)));
    }

    /// `isSlotDisabled`.
    pub fn is_disabled(&self, slot: usize) -> bool {
        self.disabled.get(slot).copied().unwrap_or(false)
    }

    /// `slotCanBeDisabled`: only empty slots.
    fn can_be_disabled(&self, slot: usize) -> bool {
        self.items.get(slot).is_some_and(ItemStack::is_empty)
    }

    /// `setSlotState(slot, enabled)`; whether it changed anything.
    pub fn set_slot_state(&mut self, slot: usize, enabled: bool) -> bool {
        if !self.can_be_disabled(slot) {
            return false;
        }
        if let Some(d) = self.disabled.get_mut(slot) {
            *d = !enabled;
        }
        true
    }

    /// `canPlaceItem`: not into a disabled slot, and the smallest stacks fill first.
    pub fn can_place_item(&self, slot: usize, stack: &ItemStack) -> bool {
        let _ = stack;
        if self.is_disabled(slot) {
            return false;
        }
        let Some(current) = self.items.get(slot) else {
            return false;
        };
        let count = current.count;
        if !current.is_empty() && count >= item::max_stack_size(current) {
            return false;
        }
        if current.is_empty() {
            return true;
        }
        !self.smaller_stack_exists(count, current, slot)
    }

    fn smaller_stack_exists(&self, size: i32, base: &ItemStack, slot: usize) -> bool {
        (slot + 1..9).any(|i| {
            !self.is_disabled(i)
                && self.items.get(i).is_some_and(|s| {
                    s.is_empty() || (s.count < size && s.same_item_same_components(base))
                })
        })
    }

    /// `getRedstoneSignal`: filled or disabled slots.
    pub fn redstone_signal(&self) -> i32 {
        let n = (0..9)
            .filter(|&i| self.is_disabled(i) || self.items.get(i).is_some_and(|s| !s.is_empty()))
            .count();
        i32::try_from(n).unwrap_or(0)
    }

    /// `setItem`: a stack put into a disabled slot enables it.
    pub fn set_item(&mut self, slot: usize, stack: ItemStack) {
        if self.is_disabled(slot) {
            self.set_slot_state(slot, true);
        }
        if let Some(target) = self.items.get_mut(slot) {
            *target = stack;
        }
    }

    /// The data slots of the menu (`containerData`).
    pub fn data(&self, index: usize) -> i32 {
        if index == 9 {
            i32::from(self.triggered)
        } else {
            i32::from(self.is_disabled(index))
        }
    }

    /// `asCraftInput`.
    pub fn craft_input(&self) -> CraftingInput {
        CraftingInput::of(3, 3, &self.items)
    }
}

fn int(nbt: &Compound, key: &str) -> Option<i32> {
    match nbt.get(key) {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

/// Fills the crafter behaviours.
pub(super) fn fill(block: BlockId, b: &mut BlockBehaviour) {
    if block == ids::CRAFTER {
        b.use_without_item = Some(use_without_item);
        b.neighbor_changed = Some(neighbor_changed);
        b.tick = Some(tick);
        b.affect_neighbors_after_removal = Some(super::dispenser::container_removed);
        b.analog_output = Some(|level, _, pos, _| match level.block_entity(pos) {
            Some(BlockEntity::Crafter(c)) => c.redstone_signal(),
            _ => 0,
        });
    }
}

/// `CrafterBlock.useWithoutItem`: the crafter menu opens.
fn use_without_item(
    level: &mut Level,
    _: BlockState,
    pos: BlockPos,
    ctx: &super::UseContext,
) -> super::Interaction {
    if let Some(BlockEntity::Crafter(c)) = level.block_entity(pos) {
        let title = c.custom_name.clone().unwrap_or_else(|| {
            soulshale_protocol::text::Component::translatable("container.crafter", vec![])
        });
        level.request_menu(crate::state::menu::container::MenuRequest {
            player: Some(ctx.player),
            menu: crate::state::menu::container::kind::MenuKind::Crafter,
            storage: crate::state::menu::container::Storage::Block(pos),
            title,
            pos,
            block: ids::CRAFTER,
        });
    }
    super::Interaction::Success
}

/// `CrafterBlock.neighborChanged`.
fn neighbor_changed(level: &mut Level, state: BlockState, pos: BlockPos, _: BlockId, _: bool) {
    let signal = level.has_neighbor_signal(pos);
    let triggered = state.flag(TRIGGERED);
    if signal && !triggered {
        level.schedule_block_tick(pos, ids::CRAFTER, 4);
        level.set_block(pos, state.set(TRIGGERED, true), 2);
        set_triggered(level, pos, true);
    } else if !signal && triggered {
        level.set_block(pos, state.set(TRIGGERED, false).set(CRAFTING, false), 2);
        set_triggered(level, pos, false);
    }
}

fn set_triggered(level: &mut Level, pos: BlockPos, triggered: bool) {
    if let Some(BlockEntity::Crafter(c)) = level.block_entity_mut(pos) {
        c.triggered = triggered;
    }
}

/// `setPlacedBy`: a crafter placed powered crafts.
pub fn set_placed_by(level: &mut Level, state: BlockState, pos: BlockPos) {
    if state.is(ids::CRAFTER) && state.flag(TRIGGERED) {
        level.schedule_block_tick(pos, ids::CRAFTER, 4);
    }
}

/// The block entity ticker (`serverTick`): the crafting state ends after 6 ticks.
/// The countdown is no slot: it leaves the crafter unchanged for hoppers.
pub fn server_tick(level: &mut Level, pos: BlockPos, state: BlockState) {
    let Some(BlockEntity::Crafter(c)) = level.block_entities.get_mut_unchanged(pos) else {
        return;
    };
    let remaining = c.crafting_ticks - 1;
    if remaining >= 0 {
        c.crafting_ticks = remaining;
        if remaining == 0 {
            level.set_block_and_update(pos, state.set(CRAFTING, false));
        }
    }
}

/// The front of the `orientation` property (`FrontAndTop.front()`).
fn front(state: BlockState) -> Direction {
    state
        .get(ORIENTATION)
        .map_or(Direction::North, FrontAndTop::front)
}

/// `tick`: `dispenseFrom`.
pub(super) fn tick(level: &mut Level, mut state: BlockState, pos: BlockPos) {
    let Some(BlockEntity::Crafter(c)) = level.block_entity(pos) else {
        return;
    };
    let mut input = c.craft_input();
    let Some(data) = level.game_data_arc().cloned() else {
        return;
    };
    let Some(recipe) = data
        .recipes
        .crafting_for_in(&input, &|m| crate::map::info(level, m).map(|i| i.scale))
    else {
        level.level_event(None, 1050, pos, 0);
        return;
    };
    let grid = [EventKind::CrafterCraft, EventKind::InventoryMoveItem]
        .iter()
        .any(|&kind| level.wants_hook(kind))
        .then(|| c.items.clone());
    let mut result = data.recipes.assemble(level.game_data(), recipe, &input);
    let recipe_id = data
        .recipes
        .crafting
        .get(recipe)
        .map(|r| r.id.clone())
        .unwrap_or_default();
    // Bukkit's `CrafterCraftEvent`: a cancelled craft does nothing; plugins may change the
    // result.
    if let Some(hooks) = level.hooks_for(EventKind::CrafterCraft) {
        let writes = level.plugin_writes();
        match crate::inventory_events::crafter_craft(&*hooks, level, pos, &recipe_id, result) {
            Some(r) => result = r,
            None => return,
        }
        if writes != level.plugin_writes() {
            // What the handlers left in the crafter is used up and leaves remainders, as the
            // result stays the event's.
            let Some(left) = ingredients_left(level, &data, pos, recipe, &input, grid.as_deref())
            else {
                return;
            };
            input = left;
            state = level.block(pos);
        }
    }
    if result.is_empty() {
        level.level_event(None, 1050, pos, 0);
        return;
    }
    let writes = level.plugin_writes();
    if let Some(BlockEntity::Crafter(c)) = level.block_entity_mut(pos) {
        c.crafting_ticks = 6;
    }
    level.set_block(pos, state.set(CRAFTING, true), 2);
    // `onCraftedBySystem` → `onCraftedPostProcess`.
    crate::map::on_crafted(level, &mut result);
    let direction = front(state);
    let result = offer(level, pos, direction, result);
    if writes != level.plugin_writes() {
        // As after `CrafterCraftEvent`: nothing came out so far.
        let Some(left) = ingredients_left(level, &data, pos, recipe, &input, grid.as_deref())
        else {
            return;
        };
        input = left;
    }
    let remainders = data.recipes.remainders(Some(recipe), &input);
    // From here on the result is out. Handlers that hear of it (the item that spawns, the
    // remainders that move) find the ingredients used up, so they cannot hand them out as well.
    let used = level.has_hooks().then(|| use_up(level, pos));
    eject(level, pos, direction, result, &recipe_id, used.as_deref());
    for rest in remainders {
        if !rest.is_empty() {
            let rest = offer(level, pos, direction, rest);
            eject(level, pos, direction, rest, &recipe_id, used.as_deref());
        }
    }
    if used.is_none() {
        use_up(level, pos);
    }
    super::container::set_changed(level, pos);
    level.block_entities.touch(pos.chunk());
}

/// Takes one item out of every slot; what the slots held before.
fn use_up(level: &mut Level, pos: BlockPos) -> Box<[ItemStack]> {
    let Some(BlockEntity::Crafter(c)) = level.block_entity_mut(pos) else {
        return Box::default();
    };
    let before = c.items.clone();
    for stack in &mut c.items {
        if !stack.is_empty() {
            stack.shrink(1);
        }
    }
    before
}

/// What the crafter at `pos` crafts from after plugins wrote the world in an event about it.
/// `None` when the crafter or its ingredients (`input`, in the slots `grid`) are gone, then it
/// fails: a handler may have handed them out (Paper crafts all the same, which doubles them).
fn ingredients_left(
    level: &mut Level,
    data: &soulshale_gamedata::GameData,
    pos: BlockPos,
    recipe: usize,
    input: &CraftingInput,
    grid: Option<&[ItemStack]>,
) -> Option<CraftingInput> {
    let Some(BlockEntity::Crafter(c)) = level.block_entity(pos) else {
        return None;
    };
    let left = c.craft_input();
    let kept = grid.is_some_and(|grid| {
        let mut slots = grid.iter().zip(&c.items);
        slots.all(|(was, now)| was.is_empty() || super::brewing::same_kind(now, was))
    });
    if kept || makes_the_same(level, data, recipe, input, &left) {
        return Some(left);
    }
    level.level_event(None, 1050, pos, 0);
    None
}

/// Whether `left`, which plugins changed, still is the `recipe` of `input` and makes the same of
/// it: moved or equal ingredients, but not an empty shulker box for a full one.
fn makes_the_same(
    level: &Level,
    data: &soulshale_gamedata::GameData,
    recipe: usize,
    input: &CraftingInput,
    left: &CraftingInput,
) -> bool {
    let recipes = &data.recipes;
    let made = |input| recipes.assemble(level.game_data(), recipe, input);
    recipes.crafting_for_in(left, &|m| crate::map::info(level, m).map(|i| i.scale)) == Some(recipe)
        && made(left) == made(input)
}

/// What a crafter is about to eject, after plugins had their say.
struct Ejected {
    stack: ItemStack,
    /// The container it goes into; without one it drops.
    into: Option<ContainerRef>,
    /// Whether it goes in one by one.
    singly: bool,
}

/// `dispenseItem` up to Paper's `InventoryMoveItemEvent`, which is about the whole stack. A
/// cancelled stack drops, as on Paper.
fn offer(level: &mut Level, pos: BlockPos, direction: Direction, stack: ItemStack) -> Ejected {
    // `HopperBlockEntity.getContainerAt`: the block container (a composter too), else a
    // random container entity at the block's centre.
    let front = super::furnace::center(pos.relative(direction));
    let Some(into) = ContainerRef::at_point(level, front) else {
        return Ejected {
            stack,
            into: None,
            singly: false,
        };
    };
    let block = match into {
        ContainerRef::Block(p) => level.block_entity(p),
        _ => None,
    };
    let container_max = match (into, block) {
        (ContainerRef::Composter(..), _) | (_, Some(BlockEntity::ChiseledBookshelf(_))) => 1,
        _ => crate::state::menu::CONTAINER_MAX,
    };
    let singly = matches!(block, Some(BlockEntity::Crafter(_)))
        || stack.count > container_max.min(item::max_stack_size(&stack));
    let from = ContainerRef::Block(pos);
    let (stack, cancelled) = super::hopper::ask_move(level, from, into, stack, None, true);
    Ejected {
        stack,
        into: (!cancelled && into.is_present(level)).then_some(into),
        singly,
    }
}

/// The rest of `dispenseItem`: into the container in front, what does not fit as an item entity.
/// `used`: what the crafter held before the craft, if its ingredients are used up already.
fn eject(
    level: &mut Level,
    pos: BlockPos,
    direction: Direction,
    ejected: Ejected,
    recipe: &str,
    used: Option<&[ItemStack]>,
) {
    let from = Some(ContainerRef::Block(pos));
    let face = Some(direction.opposite());
    let mut remaining = ejected.stack;
    if let Some(into) = ejected.into {
        while !remaining.is_empty() {
            if ejected.singly {
                let one = remaining.with_count(1);
                if !super::hopper::add_item(level, from, into, one, face).is_empty() {
                    break;
                }
                remaining.shrink(1);
                // `ComposterBlock.InputContainer.changed`: it takes one item, the others drop.
                if matches!(into, ContainerRef::Composter(..)) {
                    break;
                }
            } else {
                let before = remaining.count;
                remaining = super::hopper::add_item(level, from, into, remaining, face);
                if before == remaining.count {
                    break;
                }
            }
        }
    }
    if !remaining.is_empty() {
        super::dispenser::spawn_dispensed(level, pos, direction, remaining);
        // `CRAFTER_RECIPE_CRAFTED` for the players in the 17-block box around it.
        let c = super::furnace::center(pos);
        let area = soulshale_base::Aabb::new(
            c.x - 8.5,
            c.y - 8.5,
            c.z - 8.5,
            c.x + 8.5,
            c.y + 8.5,
            c.z + 8.5,
        );
        let mut players = Vec::new();
        level
            .entities
            .store
            .for_each_in(&area, true, |p| players.push(p));
        let held = match (used, level.block_entity(pos)) {
            _ if players.is_empty() => None,
            (Some(used), _) => Some(used.to_vec()),
            (None, Some(BlockEntity::Crafter(c))) => Some(c.items.to_vec()),
            _ => None,
        };
        if let Some(items) = held {
            for p in players {
                level.trigger(
                    p,
                    crate::state::advancements::trigger::Event::CrafterRecipeCrafted(
                        recipe.to_owned(),
                        items.clone(),
                    ),
                );
            }
        }
        level.level_event(None, 1049, pos, 0);
        level.level_event(None, 2010, pos, super::dispenser::direction_3d(direction));
    }
}
