//! Plugin events of block changes (`crate::hooks::EventKind::BlockGrow`, `BLOCK_FORM`,
//! `BLOCK_SPREAD`, `BLOCK_FADE` and kin), Bukkit's `CraftEventFactory.handleBlock*Event`: a
//! hook site asks before it writes the new state, and a cancelled event leaves the block as
//! it is. Without a listening plugin every helper is one branch.

use soulshale_base::BlockPos;
use soulshale_data::block::BlockState;

use crate::hooks::{Event, EventKind};
use crate::state::Level;
use crate::update;

/// A block state as text: `minecraft:oak_log[axis=y]` (the `key` of block change events).
pub fn state_text(state: BlockState) -> String {
    let mut text = state.block().name().to_owned();
    let mut properties = state.properties().peekable();
    if properties.peek().is_some() {
        text.push('[');
        for (i, (name, value)) in properties.enumerate() {
            if i > 0 {
                text.push(',');
            }
            text.push_str(name);
            text.push('=');
            text.push_str(value);
        }
        text.push(']');
    }
    text
}

/// Whether plugins let the block at `pos` become `new` (`kind` one of `BLOCK_GROW`,
/// `BLOCK_FORM`, `BLOCK_FADE`: `pos`, `key` the old state, `state` the new one; for
/// `BLOCK_SPREAD` see [`may_spread`]). `true` when no plugin listens.
#[inline]
pub fn allows(
    level: &mut Level,
    kind: crate::hooks::EventKind,
    pos: BlockPos,
    new: BlockState,
) -> bool {
    change_event(level, kind, pos, pos, new)
}

/// Whether plugins let the block at `source` spread to `pos`, which becomes `new`
/// (`BLOCK_SPREAD`, Bukkit's `BlockSpreadEvent`). `true` when no plugin listens.
#[inline]
pub fn may_spread(level: &mut Level, source: BlockPos, pos: BlockPos, new: BlockState) -> bool {
    change_event(level, EventKind::BlockSpread, source, pos, new)
}

/// `level.setBlock(pos, new, flags)` of a block that spreads from `source` unless a plugin
/// cancels it ([`may_spread`]); `false` when cancelled or nothing changed.
#[inline]
pub fn spread(
    level: &mut Level,
    source: BlockPos,
    pos: BlockPos,
    new: BlockState,
    flags: u32,
) -> bool {
    may_spread(level, source, pos, new) && level.set_block(pos, new, flags)
}

#[inline]
fn change_event(
    level: &mut Level,
    kind: EventKind,
    source: BlockPos,
    pos: BlockPos,
    new: BlockState,
) -> bool {
    match level.hooks_for(kind) {
        None => true,
        Some(hooks) => {
            let mut ev = Event {
                pos,
                from: crate::hooks::Place::at(crate::game_events::center(source)),
                key: state_text(level.block(pos)),
                state: Some(new),
                ..Event::new(kind)
            };
            hooks.event_level(&mut crate::hooks::LentLevel::plugin_data(level), &mut ev);
            !ev.cancelled
        }
    }
}

/// `level.setBlock(pos, new, flags)` unless a plugin cancels the change event `kind` (see
/// [`allows`]); `false` when cancelled or nothing changed.
#[inline]
pub fn set_block(
    level: &mut Level,
    kind: crate::hooks::EventKind,
    pos: BlockPos,
    new: BlockState,
    flags: u32,
) -> bool {
    allows(level, kind, pos, new) && level.set_block(pos, new, flags)
}

/// [`set_block`] with `Block.UPDATE_ALL` (`setBlockAndUpdate`).
#[inline]
pub fn set_block_and_update(
    level: &mut Level,
    kind: crate::hooks::EventKind,
    pos: BlockPos,
    new: BlockState,
) -> bool {
    allows(level, kind, pos, new) && level.set_block_and_update(pos, new)
}

/// Whether plugins let fire start at `pos` (`BLOCK_IGNITE`, Bukkit's `BlockIgniteEvent`):
/// `cause` from `crate::hooks::codes::ignite_cause`, `entity` and `player` the cause when known (0
/// otherwise). `true` when no plugin listens.
#[inline]
pub fn may_ignite(level: &Level, pos: BlockPos, cause: u32, entity: u128, player: u128) -> bool {
    let world = crate::hooks::HookWorld::of(level);
    ignite_event(level, world, pos, cause, entity, player, None)
}

/// [`may_ignite`] of a fire that the block at `source` lights (lava, spreading fire, a
/// dispenser).
#[inline]
pub fn block_may_ignite(level: &Level, pos: BlockPos, cause: u32, source: BlockPos) -> bool {
    let world = crate::hooks::HookWorld::of(level);
    ignite_event(level, world, pos, cause, 0, 0, Some(source))
}

/// [`may_ignite`] in the tick of the entity `entity`, with `entities` taken out of `level`.
#[inline]
pub fn entity_may_ignite(
    level: &Level,
    entities: &crate::state::Entities,
    pos: BlockPos,
    cause: u32,
    entity: u128,
) -> bool {
    let world = crate::hooks::HookWorld::split(level, entities);
    ignite_event(level, world, pos, cause, entity, 0, None)
}

#[inline]
fn ignite_event(
    level: &Level,
    world: crate::hooks::HookWorld<'_>,
    pos: BlockPos,
    cause: u32,
    entity: u128,
    player: u128,
    source: Option<BlockPos>,
) -> bool {
    match level.hooks_for(EventKind::BlockIgnite) {
        None => true,
        Some(hooks) => {
            let from = crate::game_events::center(source.unwrap_or(pos));
            let mut ev = Event {
                pos,
                flags: u32::from(source.is_some()),
                from: crate::hooks::Place::at(from),
                cause,
                entity,
                player,
                state: Some(level.block(pos)),
                ..Event::new(EventKind::BlockIgnite)
            };
            hooks.event(world, &mut ev);
            !ev.cancelled
        }
    }
}

/// [`may_ignite`] of a fire the projectile `id` lights: the shooter causes it, the kind of the
/// projectile gives the cause. `entities` are those of `level`, which a tick may have lent out.
#[inline]
pub fn may_projectile_ignite(
    level: &Level,
    entities: &crate::state::Entities,
    pos: BlockPos,
    id: soulshale_world::entity::EntityId,
    shooter: Option<soulshale_world::entity::EntityId>,
) -> bool {
    use crate::hooks::codes::ignite_cause;
    use soulshale_data::entity::ids;
    let Some(hooks) = level.hooks_for(EventKind::BlockIgnite) else {
        return true;
    };
    let cause = match entities.store.get(id).map(|e| e.kind()) {
        Some(ids::SMALL_FIREBALL | ids::FIREBALL) => ignite_cause::FIREBALL,
        Some(ids::ARROW) => ignite_cause::ARROW,
        _ => ignite_cause::FLINT_AND_STEEL,
    };
    let igniter = shooter.and_then(|s| entities.store.get(s));
    let player = igniter
        .as_ref()
        .filter(|e| e.kind() == ids::PLAYER)
        .map_or(0, soulshale_world::entity::EntityRef::uuid);
    let mut ev = Event {
        pos,
        cause,
        entity: igniter
            .or_else(|| entities.store.get(id))
            .map_or(0, |e| e.uuid()),
        player,
        state: Some(level.block(pos)),
        ..Event::new(EventKind::BlockIgnite)
    };
    hooks.event(crate::hooks::HookWorld::split(level, entities), &mut ev);
    !ev.cancelled
}

/// Fires the event `build` makes of an empty event of `kind` (filling what the kind documents)
/// when a plugin listens to `kind`: the event with the handlers' changes, `None` when no plugin
/// listens.
#[inline]
pub fn fire(level: &Level, kind: EventKind, build: impl FnOnce(Event) -> Event) -> Option<Event> {
    let hooks = level.hooks_for(kind)?;
    let mut ev = build(Event::new(kind));
    hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
    Some(ev)
}

/// Whether plugins let the event `build` makes happen (see [`fire`]); `true` when no plugin
/// listens.
#[inline]
pub fn passes(level: &Level, kind: EventKind, build: impl FnOnce(Event) -> Event) -> bool {
    fire(level, kind, build).is_none_or(|ev| !ev.cancelled)
}

/// `ENTITY_BLOCK_FORM` (Bukkit's `EntityBlockFormEvent`): whether plugins let the entity `id` of
/// `entities` form `state` at `pos` (a snow golem's snow, the rose of the wither's victim).
pub fn entity_may_form(
    level: &Level,
    entities: &crate::state::Entities,
    id: soulshale_world::entity::EntityId,
    pos: BlockPos,
    state: BlockState,
) -> bool {
    let Some(hooks) = level.hooks_for(EventKind::EntityBlockForm) else {
        return true;
    };
    let mut ev = Event {
        pos,
        key: state_text(level.block(pos)),
        state: Some(state),
        entity: entities.store.get(id).map_or(0, |e| e.uuid()),
        ..Event::new(EventKind::EntityBlockForm)
    };
    hooks.event(crate::hooks::HookWorld::split(level, entities), &mut ev);
    !ev.cancelled
}

/// [`fire`] of an event in the middle of block updates about `state` at `pos`: the handlers get
/// the level writable, as on Paper, unless stacks are on their way
/// ([`Level::while_moving_items`]). The site goes on with `state`, as Vanilla does with the state
/// it read. With the event comes whether that block was broken with its drops in it
/// ([`dropped_since`]): the site then leaves it alone, as placing or dropping it again would copy
/// it.
#[inline]
fn fire_update(
    level: &mut Level,
    kind: EventKind,
    pos: BlockPos,
    state: BlockState,
    build: impl FnOnce(Event) -> Event,
) -> Option<(Event, bool)> {
    let hooks = level.hooks_for(kind)?;
    let mut ev = build(Event {
        pos,
        state: Some(state),
        ..Event::new(kind)
    });
    if level.moves_items() {
        hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
        return Some((ev, false));
    }
    let dropped = level.blocks_dropped;
    hooks.event_level(&mut crate::hooks::LentLevel::of(level), &mut ev);
    Some((ev, dropped_since(level, dropped, pos, state)))
}

/// Whether the block `state` at `pos` is gone and blocks dropped since `dropped` was
/// [`Level::blocks_dropped`].
#[inline]
pub(crate) fn dropped_since(level: &Level, dropped: u64, pos: BlockPos, state: BlockState) -> bool {
    dropped != level.blocks_dropped && level.block(pos).block() != state.block()
}

/// The power a redstone component at `pos` gets (`BLOCK_REDSTONE`, Bukkit's
/// `BlockRedstoneEvent`): `new` unless a plugin changes it, `old` when the block was
/// broken in the event.
#[inline]
pub fn redstone(level: &mut Level, pos: BlockPos, state: BlockState, old: i32, new: i32) -> i32 {
    let kind = crate::hooks::EventKind::BlockRedstone;
    match fire_update(level, kind, pos, state, |base| Event {
        value: i64::from(old),
        extra: i64::from(new),
        ..base
    }) {
        None => new,
        Some((_, true)) => old,
        Some((ev, false)) => i32::try_from(ev.extra.clamp(0, 15)).unwrap_or(new),
    }
}

/// The UUID of an entity for an event (0 for none or unknown).
#[inline]
pub fn uuid(level: &Level, id: Option<soulshale_world::entity::EntityId>) -> u128 {
    let Some(id) = id else { return 0 };
    if let Some(e) = level.entities.store.get(id) {
        return e.uuid();
    }
    // The source of a game event that was removed meanwhile.
    let gone = level.entities.event_source.filter(|&(s, _)| s == id);
    gone.map_or(0, |(_, uuid)| uuid)
}

/// Whether plugins let the block at `pos` react to a neighbour update from the `source` block
/// at `from` (`BLOCK_PHYSICS`, Bukkit's `BlockPhysicsEvent`; `key` the source block's default
/// state). `true` when no plugin listens, `false` when the block was broken in the event: Paper
/// 26.4.1 goes on there and places it again (a lamp dropped in its event is there twice).
#[inline]
pub fn physics(
    level: &mut Level,
    pos: BlockPos,
    state: BlockState,
    source: soulshale_data::block::BlockId,
    from: BlockPos,
) -> bool {
    fire_physics(level, pos, state, (from, source.default_state()))
        .is_none_or(|(ev, broken)| !ev.cancelled && !broken)
}

/// Fires `BLOCK_PHYSICS` of `state` at `pos` (see [`fire_update`]); `source` is the block that
/// changed.
#[inline]
fn fire_physics(
    level: &mut Level,
    pos: BlockPos,
    state: BlockState,
    (from, source): (BlockPos, BlockState),
) -> Option<(Event, bool)> {
    fire_update(level, EventKind::BlockPhysics, pos, state, |base| Event {
        key_state: Some(source),
        from: crate::hooks::Place {
            pos: [f64::from(from.x), f64::from(from.y), f64::from(from.z)],
            ..crate::hooks::Place::default()
        },
        ..base
    })
}

/// Whether plugins let the change of the block at `pos` from `old` to `state` (set with
/// `flags`) reach the shapes of its neighbours: the `BLOCK_PHYSICS` event of the changed block
/// itself, where Paper fires it. The handlers get the level writable where the neighbours'
/// events of the same change do ([`update::NEIGHBORS`]), where the block only changed its state
/// and with [`update::LEND`]. Any other change can be part of a larger one (a moved block, a
/// golem's pattern) that still holds blocks it read before: there plugin writes wait, so they
/// cannot copy those blocks.
#[cold]
pub(crate) fn changed(
    level: &mut Level,
    pos: BlockPos,
    old: BlockState,
    state: BlockState,
    flags: u32,
) -> bool {
    if flags & update::NO_OWN_EVENT != 0 {
        return true;
    }
    let lent = flags & (update::NEIGHBORS | update::LEND) != 0 || old.block() == state.block();
    let fired = if lent {
        fire_physics(level, pos, state, (pos, state))
    } else {
        level.while_moving_items(|level| fire_physics(level, pos, state, (pos, state)))
    };
    fired.is_none_or(|(ev, _)| !ev.cancelled)
}

/// Whether plugins let the plant at `pos` go, which cannot stay there or whose other half a
/// player breaks (`BLOCK_PHYSICS` of the block there about itself, as on Paper). `true` when
/// no plugin listens.
#[inline]
pub(crate) fn plant_goes(level: &mut Level, pos: BlockPos) -> bool {
    if !level.wants_hook(EventKind::BlockPhysics) {
        return true;
    }
    let state = level.block(pos);
    fire_physics(level, pos, state, (pos, state)).is_none_or(|(ev, _)| !ev.cancelled)
}

/// `BLOCK_DISPENSE_LOOT` (Bukkit's `BlockDispenseLootEvent`) of a trial spawner or vault at
/// `pos` ejecting `items` from `table` (for `player`, 0 for none): whether it goes on; a
/// handler may change the items.
pub fn dispense_loot(
    level: &Level,
    pos: BlockPos,
    player: u128,
    table: &str,
    items: &mut Vec<crate::item::ItemStack>,
) -> bool {
    let kind = crate::hooks::EventKind::BlockDispenseLoot;
    let Some(ev) = fire(level, kind, |base| Event {
        pos,
        player,
        key: table.to_owned(),
        item: crate::hooks::items_snbt(&*items),
        ..base
    }) else {
        return true;
    };
    if let Some(loot) = crate::hooks::drops_out(&ev) {
        *items = loot;
    }
    !ev.cancelled
}

/// `BLOCK_DESTROY` (Paper's `BlockDestroyEvent`) of `state` at `pos` turning into `fluid`,
/// then its break particles and drops (by `breaker`) unless a plugin stopped them: false when
/// cancelled (the block stays).
pub fn destroy(
    level: &mut Level,
    pos: BlockPos,
    state: BlockState,
    fluid: BlockState,
    drop: bool,
    breaker: Option<soulshale_world::entity::EntityId>,
) -> bool {
    let kind = crate::hooks::EventKind::BlockDestroy;
    let ev = fire(level, kind, |base| Event {
        pos,
        key: state_text(state),
        state: Some(fluid),
        flags: u32::from(drop) | 2,
        ..base
    });
    let (drop, effect) = match ev {
        Some(ev) if ev.cancelled => return false,
        Some(ev) => (ev.flags & 1 != 0, ev.flags & 2 != 0),
        None => (drop, true),
    };
    if effect {
        super::drops::destroy_particles(level, pos, state);
    }
    if drop {
        super::drops::drop_resources(level, pos, state, breaker);
    }
    true
}
