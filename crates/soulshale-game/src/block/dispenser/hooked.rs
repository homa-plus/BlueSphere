//! The plugin events of dispensers (`BLOCK_FAILED_DISPENSE`, `BLOCK_PRE_DISPENSE`,
//! `BLOCK_SHEAR_ENTITY`, `TNT_PRIME` by a dispenser), fired only when a plugin listens.

use crate::actions::{Game, MobShear};

use crate::hooks::EventKind;
use soulshale_base::BlockPos;
use soulshale_data::block::BlockState;
use soulshale_world::entity::EntityId;

use crate::block::hook_events;
use crate::item::ItemStack;
use crate::state::Level;

/// `BLOCK_FAILED_DISPENSE` (Paper's `BlockFailedDispenseEvent`): the dispenser is empty.
pub(super) fn failed(level: &Level, pos: BlockPos, state: BlockState) {
    hook_events::fire(level, EventKind::BlockFailedDispense, |base| {
        crate::hooks::Event {
            pos,
            state: Some(state),
            ..base
        }
    });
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
