//! The plugin events of dispensers (`BLOCK_FAILED_DISPENSE`, `BLOCK_PRE_DISPENSE`,
//! `BLOCK_SHEAR_ENTITY`, `TNT_PRIME` by a dispenser), fired only when a plugin listens.

use super::equipment::{Equip, dispense_equipment};
use super::{Behaviour, Source, arms, taken};
use crate::actions::{Game, MinecartActions, MobShear};

use crate::hooks::EventKind;
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_block::StateExt;
use soulshale_data::block::BlockState;
use soulshale_world::entity::EntityId;

use crate::block::hook_events;
use crate::item::ItemStack;
use crate::state::Level;

/// `BLOCK_FAILED_DISPENSE` (Paper's `BlockFailedDispenseEvent`): the dispenser is empty. Whether
/// its click and game event play.
pub(super) fn failed(level: &Level, pos: BlockPos, state: BlockState) -> bool {
    hook_events::passes(level, EventKind::BlockFailedDispense, |base| {
        crate::hooks::Event {
            pos,
            state: Some(state),
            ..base
        }
    })
}

/// How often a plugin's replacement may be replaced in turn, each time by an item dispensed in
/// another way (Paper goes on until its stack overflows).
const MAX_REPLACED: u32 = 16;

/// Dispenses `stack` in the way of its item, with the events before it (Paper's
/// `BlockDispenseArmorEvent` where somebody in front can wear it, else its `BlockDispenseEvent`).
/// Returns what is left of `stack`, `None` when the slot keeps what it holds: a cancelled event, a
/// slot changed by plugins, or another item a plugin had dispensed instead. `depth` counts the
/// replacements before this one, which come from no slot.
pub(super) fn dispense(
    level: &mut Level,
    state: BlockState,
    mut source: Source,
    mut stack: ItemStack,
    depth: u32,
) -> Option<ItemStack> {
    let dropper = state.block() == soulshale_data::block::ids::DROPPER;
    let way = |level: &Level, stack: &ItemStack| {
        if dropper {
            Behaviour::Default
        } else {
            super::behaviour_of(level.game_data(), stack)
        }
    };
    let behaviour = way(level, &stack);
    let target = source.target();
    let worn = match behaviour {
        Behaviour::Equipment => true,
        Behaviour::WitherSkull => !arms::finishes_wither(level, target),
        Behaviour::CarvedPumpkin => !arms::finishes_golem(level, target),
        _ => false,
    };
    if worn {
        if depth == 0 {
            taken::take_out(level, source, &stack);
        }
        match level.while_moving_items(|level| dispense_equipment(level, source, &mut stack)) {
            Equip::Worn => {
                super::play_success(level, source);
                return Some(stack);
            }
            Equip::Other(item) => {
                if depth == 0 {
                    taken::put_back(level, source, stack);
                }
                if depth < MAX_REPLACED {
                    dispense(level, state, source, item.with_count(1), depth + 1);
                }
                return None;
            }
            Equip::No if behaviour != Behaviour::Equipment => {
                super::play_failure(level, source);
                return Some(stack);
            }
            Equip::No => {
                if depth == 0 && !taken::put_back(level, source, stack.clone()) {
                    return None;
                }
            }
        }
    }
    let Some(hooks) = level.hooks_for(EventKind::BlockDispense) else {
        if depth == 0 {
            taken::take_out(level, source, &stack);
        }
        return Some(super::dispense(level, source, stack, behaviour));
    };
    let (velocity, drops) = velocity(level, source, &stack, behaviour);
    let mut ev = crate::hooks::Event {
        pos: source.pos,
        state: Some(state),
        item: crate::hooks::item_snbt(&stack.with_count(1)),
        to: crate::hooks::Place {
            pos: [velocity.x, velocity.y, velocity.z],
            ..crate::hooks::Place::default()
        },
        ..crate::hooks::Event::new(EventKind::BlockDispense)
    };
    let writes = level.plugin_writes();
    hooks.event_level(&mut crate::hooks::LentLevel::with_entities(level), &mut ev);
    if ev.cancelled
        || depth == 0 && !still_holds(level, writes, source.pos, state, &stack, source.slot)
    {
        return None;
    }
    let [x, y, z] = ev.to.pos;
    let asked = Vec3::new(x, y, z);
    let aims = matches!(
        behaviour,
        Behaviour::Projectile | Behaviour::Tnt | Behaviour::Boat | Behaviour::Minecart
    );
    source.velocity = (drops || aims && asked != velocity).then_some(asked);
    let Some(item) = replacement(&ev) else {
        if depth == 0 {
            taken::take_out(level, source, &stack);
        }
        return Some(super::dispense(level, source, stack, behaviour));
    };
    if way(level, &item) != behaviour {
        if depth < MAX_REPLACED {
            source.velocity = None;
            dispense(level, state, source, item.with_count(1), depth + 1);
        }
        return None;
    }
    if drops {
        if depth == 0 {
            taken::take_out(level, source, &stack);
        }
        // `DropItemDispenseBehavior`: the whole replacement drops for one item of the slot.
        level.while_moving_items(|level| super::drop_dispensed(level, source, item));
        super::play_success(level, source);
        stack.shrink(1);
        return Some(stack);
    }
    // The other behaviours use up nothing for a replacement.
    super::dispense(level, source, item.with_count(1), behaviour);
    None
}

/// The item a plugin put in place of the event's.
pub(super) fn replacement(ev: &crate::hooks::Event) -> Option<ItemStack> {
    let item = ev.item_out.as_deref().and_then(crate::hooks::parse_item)?;
    (!item.is_empty()).then_some(item)
}

/// The velocity Paper's `BlockDispenseEvent` starts with: the movement of an item that drops
/// (true: it is drawn here, before the event), the direction of a projectile, the place of TNT, a
/// boat or a minecart, the block in front for what acts on it.
fn velocity(
    level: &mut Level,
    source: Source,
    stack: &ItemStack,
    behaviour: Behaviour,
) -> (Vec3, bool) {
    let target = source.target();
    let normal = |[x, y, z]: [i32; 3]| Vec3::new(f64::from(x), f64::from(y), f64::from(z));
    let place = match behaviour {
        Behaviour::Default | Behaviour::Equipment => None,
        Behaviour::Projectile => Some(normal(source.facing.normal())),
        Behaviour::Tnt => Some(arms::tnt_place(target)),
        Behaviour::Boat => super::boat_place(level, source, stack).map(|(_, at)| at),
        Behaviour::Minecart => Game::dispense_place(level, source.pos, source.facing),
        Behaviour::Entity | Behaviour::SpawnEgg | Behaviour::Shears => Some(Vec3::ZERO),
        _ => acts_in_front(level, target, stack, behaviour)
            .then(|| normal([target.x, target.y, target.z])),
    };
    match place {
        Some(at) => (at, false),
        None => (super::drop_movement(level, source.facing), true),
    }
}

/// `BLOCK_PRE_DISPENSE` (Paper's `BlockPreDispenseEvent`): whether the dispense goes on. The
/// handlers get the level writable, as on Paper: what they drop joins the world inside the event.
/// When they wrote the world, the dispenser must still hold the stack it read ([`still_holds`]).
pub(super) fn pre(
    level: &mut Level,
    pos: BlockPos,
    state: BlockState,
    stack: &ItemStack,
    slot: usize,
) -> bool {
    let Some(hooks) = level.hooks_for(EventKind::BlockPreDispense) else {
        return true;
    };
    let mut ev = crate::hooks::Event {
        pos,
        state: Some(state),
        item: crate::hooks::item_snbt(stack),
        value: i64::try_from(slot).unwrap_or(0),
        ..crate::hooks::Event::new(EventKind::BlockPreDispense)
    };
    let writes = level.plugin_writes();
    hooks.event_level(&mut crate::hooks::LentLevel::with_entities(level), &mut ev);
    !ev.cancelled && still_holds(level, writes, pos, state, stack, slot)
}

/// Whether the dispenser `state` at `pos` still holds the `stack` read from `slot` before an event,
/// where [`Level::plugin_writes`] was `writes`: else nothing goes out this time (no stale copy is
/// dispensed).
pub(super) fn still_holds(
    level: &Level,
    writes: u64,
    pos: BlockPos,
    state: BlockState,
    stack: &ItemStack,
    slot: usize,
) -> bool {
    writes == level.plugin_writes()
        || (level.block(pos) == state
            && crate::block::ContainerRef::Block(pos).get(level, slot) == *stack)
}

/// Whether `stack` finds something to act on at `target`, for the behaviours that drop it
/// otherwise; the others say yes.
fn acts_in_front(level: &Level, target: BlockPos, stack: &ItemStack, behaviour: Behaviour) -> bool {
    let state = level.block(target);
    match behaviour {
        Behaviour::FilledBucket => super::bucket::empties_into(stack, state),
        Behaviour::PowderSnowBucket => state.is_air(),
        Behaviour::EmptyBucket => super::bucket::fills_from(state),
        Behaviour::GlassBottle => {
            super::full_beehive(state) || crate::block::fluid::is_water(level.fluid(target))
        }
        Behaviour::Glowstone => state.is(soulshale_data::block::ids::RESPAWN_ANCHOR),
        Behaviour::Honeycomb => super::waxed(state).is_some(),
        Behaviour::Potion => arms::makes_mud(stack, state),
        // The chested horse or sulfur cube that takes it.
        Behaviour::Chest | Behaviour::SulfurCube => {
            let mut found = false;
            let store = &level.entities.store;
            store.for_each_in(&Aabb::of_block(target), false, |id| {
                found |= level.entities.mob(id).is_some();
            });
            found
        }
        _ => true,
    }
}

/// `TNT_PRIME` of TNT at `target` lit by the dispenser at `dispenser`: whether it primes.
pub(super) fn may_prime(level: &Level, target: BlockPos, dispenser: BlockPos) -> bool {
    let cause = crate::hooks::codes::tnt_cause::DISPENSER;
    crate::block::tnt::may_prime(level, target, cause, None, Some(dispenser))
}

/// `BLOCK_SHEAR_ENTITY` (Bukkit's `BlockShearEntityEvent`) for the first of `candidates` that is
/// ready to be sheared: whether it goes on. The drops are not known before: the list is empty.
pub(super) fn may_shear(
    level: &Level,
    dispenser: BlockPos,
    candidates: &[EntityId],
    tool: &ItemStack,
) -> bool {
    if level.hooks_for(EventKind::BlockShearEntity).is_none() {
        return true;
    }
    let Some(&id) = candidates.iter().find(|&&id| {
        level
            .entities
            .mob(id)
            .is_some_and(|m| Game::shear_ready(level.game_data(), m))
    }) else {
        return true;
    };
    hook_events::passes(level, EventKind::BlockShearEntity, |base| {
        crate::hooks::Event {
            pos: dispenser,
            state: Some(level.block(dispenser)),
            other_item: crate::hooks::item_snbt(tool),
            entity: hook_events::uuid(level, Some(id)),
            ..base
        }
    })
}
