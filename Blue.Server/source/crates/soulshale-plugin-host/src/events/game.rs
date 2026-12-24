//! The events of the generic hook kinds: one Rust record ([`GameEvent`]) the server fills per
//! kind, fired as the typed record of the kind.

use super::bus;
use super::{NewText, TextSlot};
use crate::api::events::convert::Conv;
use crate::{Location, PluginHost};

/// An event of the generic hook kinds: the server fills what the kind documents, [`PluginHost::game_event`] writes back what the handlers changed (the
/// server applies what the kind allows).
#[derive(Debug, Default)]
pub struct GameEvent<'a> {
    /// One of [`soulshale_abi::events::event`].
    pub kind: u32,
    /// Cancelled (in: already cancelled by the server; out: the handlers' decision).
    pub cancelled: bool,
    /// The world.
    pub world: u32,
    /// The entity the event is about (0 for none).
    pub entity: u128,
    /// Its type.
    pub entity_type: &'a str,
    /// A second entity.
    pub other: u128,
    /// Its type.
    pub other_type: &'a str,
    /// A third entity.
    pub source: u128,
    /// The player behind it.
    pub player: u128,
    /// A code of the kind.
    pub cause: u32,
    /// An identifier of the kind.
    pub key: &'a str,
    /// The block state of the kinds that take one in `key`, in place of its text there.
    pub key_state: Option<u32>,
    /// A block.
    pub pos: [i32; 3],
    /// A block state as text.
    pub state: &'a str,
    /// The block state, in place of its text in `state`.
    pub block_state: Option<u32>,
    /// Where from.
    pub from: Location,
    /// Where to.
    pub to: Location,
    /// An item or a list of items as SNBT.
    pub item: &'a str,
    /// A second item as SNBT.
    pub other_item: &'a str,
    /// A text.
    pub text: &'a str,
    /// A number.
    pub amount: f64,
    /// An integer.
    pub value: i64,
    /// A second integer.
    pub extra: i64,
    /// Flags.
    pub flags: u32,
    /// Out: the item (SNBT) a handler put in place of `item`.
    pub item_out: Option<String>,
    /// Out: the text a handler put in place of `text`.
    pub text_out: Option<NewText>,
    /// A list of entities (UUIDs), for the kinds about many.
    pub entities: &'a [u128],
    /// The blocks about to change, for `GROWTH_BLOCKS`; the handlers' changes come back in it.
    pub blocks: Option<&'a mut PlannedBlocks>,
}

/// The blocks about to change, one entry per block in each list.
#[derive(Debug, Default)]
pub struct PlannedBlocks {
    /// Where.
    pub blocks: Vec<soulshale_abi::BlockPos>,
    /// The states they get; changeable. Not checked.
    pub states: Vec<soulshale_abi::BlockState>,
    /// 0 leaves a block as it is.
    pub keep: Vec<soulshale_abi::Bool>,
}

impl PluginHost {
    /// Fires an event of the generic hook kinds when a plugin listens; `world` is the event's
    /// world when the caller owns it (handlers may then touch it). Writes the handlers' changes
    /// back into `event`; returns whether it was fired.
    pub fn game_event(
        &self,
        world: Option<&mut dyn crate::api::World>,
        event: &mut GameEvent<'_>,
    ) -> bool {
        self.dispatch_game(bus::Scope::Local(world), event)
    }

    /// [`Self::game_event`] while the global owner holds the worlds (shared menu actions, closed
    /// connections).
    pub fn menu_event(
        &self,
        worlds: &mut dyn crate::GlobalWorlds,
        event: &mut GameEvent<'_>,
    ) -> bool {
        self.dispatch_game(bus::Scope::Global(worlds), event)
    }

    fn dispatch_game(&self, scope: bus::Scope<'_>, event: &mut GameEvent<'_>) -> bool {
        let kind = event.kind;
        if kind == crate::packets::translations::LOCALE_EVENT {
            self.inner
                .packets
                .translations
                .set_locale(event.entity, event.key);
        }
        let removal = removal_of(event);
        if !self.inner.events.wants(kind)
            && !removal.is_some_and(|entity| self.inner.events.removal_watch.watched(entity))
        {
            return false;
        }
        let fired = self.fire_game(scope, event);
        // the watches of the entity end with its removal event, also one made by a handler
        if let Some(entity) = removal {
            self.inner.events.removal_watch.fired(entity);
        }
        fired
    }

    fn fire_game(&self, scope: bus::Scope<'_>, event: &mut GameEvent<'_>) -> bool {
        let kind = event.kind;
        let Some(list) = bus::Slot::of(kind).and_then(|slot| self.inner.events.list(slot)) else {
            return false;
        };
        let cancelled = event.cancelled;
        let mut text = TextSlot::new();
        let cancelled = self.inner.fire_list(
            &list,
            kind,
            scope,
            None,
            cancelled,
            &mut |c: &mut bool, conv: &mut Conv, h: bus::Handlers<'_>| {
                crate::api::events::game::fire(event, &mut text, c, conv, h);
            },
        );
        event.cancelled = cancelled;
        event.text_out = text.take();
        true
    }
}

/// The entity of a `REMOVE_FROM_WORLD` event, whose removal a plugin may watch
/// (`entities.watch_removal`).
fn removal_of(event: &GameEvent<'_>) -> Option<u128> {
    use soulshale_abi::events::{event, gameplay_action};
    (event.kind == event::ENTITY_WORLD_CHANGE
        && event.flags >> 24 == gameplay_action::REMOVE_FROM_WORLD)
        .then_some(event.entity)
}

impl PluginHost {
    /// [`crate::Handover::hold_for_generators`] of the server; just runs `f` without one.
    pub fn hold_for_generators(&self, world: &mut dyn crate::api::World, f: &mut dyn FnMut()) {
        match self.inner.server().and_then(|server| server.handover()) {
            Some(handover) => handover.hold_for_generators(world, f),
            None => f(),
        }
    }

    /// Whether a plugin watches the removal of `entity` (`entities.watch_removal`): its
    /// `REMOVE_FROM_WORLD` event is fired while no handler of its kind is armed.
    #[inline]
    pub fn removal_watched(&self, entity: u128) -> bool {
        self.inner.events.removal_watch.watched(entity)
    }

    /// Whether a plugin listens to the kind of the game event `kind` of `entity` with `flags`,
    /// or watches the removal it is about (`entities.watch_removal`).
    #[inline]
    pub fn wants_game_event(&self, kind: u32, entity: u128, flags: u32) -> bool {
        use soulshale_abi::events::{event, gameplay_action};
        self.inner.events.wants(kind)
            || kind == crate::packets::translations::LOCALE_EVENT
            || kind == event::ENTITY_WORLD_CHANGE
                && flags >> 24 == gameplay_action::REMOVE_FROM_WORLD
                && self.inner.events.removal_watch.watched(entity)
    }
}

impl PluginHost {
    /// The handlers that take the next batch of `BLOCK_PHYSICS` events
    /// ([`Self::physics_batch`]); `None` unless every handler of the kind takes batches
    /// ([`soulshale_abi::events::subscribe_flag::BATCH`]): the caller fires the single events.
    pub fn physics_batch_taker(&self) -> Option<bus::BatchTaker> {
        let kind = soulshale_abi::events::event::BLOCK_PHYSICS;
        bus::BatchTaker::of(&self.inner.events, bus::Slot::of(kind)?)
    }

    /// Fires the `BLOCK_PHYSICS` events of one block change's neighbours (`entries`, at least
    /// 2, in their order; `source` the world's index and the changed block's state) in one
    /// call. `world` as in [`PluginHost::game_event`], writable only for a `taker` that
    /// [`bus::BatchTaker::stops`]: the world sets `changed` with the first write. With `own`
    /// (only for a `taker` that [`bus::BatchTaker::takes_own`]) the last entry is the event of the
    /// changed block itself, and the handler sets it before that one. Writes each
    /// entry's outcome to its `cancelled` (0 when it comes in); returns how many entries were
    /// fired, fewer than all when a handler's write ended the batch.
    pub fn physics_batch(
        &self,
        taker: &bus::BatchTaker,
        world: Option<&mut dyn crate::api::World>,
        source: (u32, u32),
        (changed, own): (
            &std::sync::atomic::AtomicU32,
            Option<&std::sync::atomic::AtomicU32>,
        ),
        entries: &mut [soulshale_abi::events::PhysicsEntry],
    ) -> usize {
        use soulshale_abi::events::{self as ev, event};
        let count = entries.len();
        let mut fired = count;
        self.inner.fire_batch(
            taker,
            event::BLOCK_PHYSICS_BATCH,
            world,
            &mut |c: &mut bool, conv: &mut Conv, h: bus::Handlers<'_>| {
                let record = bus::record!(
                    h,
                    c,
                    event::BLOCK_PHYSICS_BATCH,
                    ev::PhysicsBatchEvent {
                        world: conv.world(source.0),
                        source_state: source.1,
                        entries: soulshale_abi::ItemsMut {
                            ptr: entries.as_mut_ptr(),
                            len: count,
                        },
                        changed: changed.as_ptr().cast_const(),
                        fired: 0,
                        reserved: 0,
                        own: own.map_or(std::ptr::null_mut(), std::sync::atomic::AtomicU32::as_ptr),
                    }
                );
                if taker.stops() && record.fired != 0 {
                    fired = usize::try_from(record.fired).map_or(count, |n| n.min(count));
                }
                // The entries are outside the record: a cancel counts as its change.
                let mut cancels = false;
                for e in entries.iter_mut() {
                    cancels |= e.cancelled != 0;
                    e.cancelled = u32::from(e.cancelled != 0);
                }
                if cancels {
                    bus::note_out_write();
                }
            },
        );
        fired
    }
}
