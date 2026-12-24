//! The transfer guard of inventory slots: the game changed a slot after a plugin wrote it in an
//! event and before the write applied.
//!
//! The game's change stays and that write is dropped, no other write of the callback for its own
//! sake. Items the callback moves must exist once all the same, so what moves the same items goes
//! with the write: a write that hands out what the slot held (the game may have used it), and a
//! write that takes away what the dropped one was to put somewhere. Items count by their name, as
//! a plugin may change the stack on its way.

use rustc_hash::FxHashSet;

use super::super::World;
use super::gone::Barred;
use super::{
    Aspect, Carried, Seen, SlotsOf, Take, TooLate, Write, WriteBehind, call_name, plugin_name,
};
use soulshale_abi::inventories::SlotContent;
use soulshale_abi::item_stack;

/// What stands for every item: the drops of a block nobody knows before it breaks.
fn anything() -> Carried {
    Carried {
        name: String::new(),
        data: None,
        count: i32::MAX,
    }
}

/// What a write to slots moves.
pub(super) struct Moved {
    /// What the slots held for the plugin when it made the write.
    held: Vec<Carried>,
    /// What it puts there that they did not hold.
    puts: Vec<Carried>,
    /// What they held that it does not put back.
    takes: Vec<Carried>,
    /// Whether reads see the write already: a later write of the callback knows of it.
    seen: bool,
}

impl Moved {
    /// What the write of `seen` to the slots `aspects` of `world` moves.
    pub(super) fn new(
        world: &dyn World,
        queue: &WriteBehind,
        aspects: &[(Aspect, Option<u64>)],
        seen: &[(Aspect, Seen)],
    ) -> Moved {
        let held: Vec<Carried> = aspects
            .iter()
            .flat_map(|(aspect, _)| {
                queue
                    .seen(aspect, |seen| items(world, seen))
                    .unwrap_or_else(|| {
                        let take = aspect.slot(world.handle());
                        take.and_then(|t| world.carried(&t)).unwrap_or_default()
                    })
            })
            .collect();
        let new: Vec<Carried> = seen.iter().flat_map(|(_, s)| items(world, s)).collect();
        Moved {
            puts: without(&new, &held),
            takes: without(&held, &new),
            held,
            seen: !seen.is_empty(),
        }
    }
}

/// The items of a slot that reads see as `seen`.
fn items(world: &dyn World, seen: &Seen) -> Vec<Carried> {
    let content = match seen {
        Seen::Stack(stack) => SlotContent {
            item: 0,
            count: 0,
            stack: stack.handle(),
        },
        Seen::Content(item, count, stack) => SlotContent {
            item: *item,
            count: *count,
            stack: stack.handle(),
        },
        _ => return Vec::new(),
    };
    if content.stack == item_stack::EMPTY && (content.item == 0 || content.count <= 0) {
        return Vec::new();
    }
    world.carried_by(&content)
}

/// `items` without as many of each name as `others` has.
fn without(items: &[Carried], others: &[Carried]) -> Vec<Carried> {
    let mut others = others.to_vec();
    let mut left = items.to_vec();
    for item in &mut left {
        for other in others.iter_mut().filter(|o| o.name == item.name) {
            let same = item.count.min(other.count);
            item.count -= same;
            other.count -= same;
        }
    }
    left.retain(|item| item.count > 0);
    left
}

/// Whether both have an item of one name.
fn share(a: &[Carried], b: &[Carried]) -> bool {
    a.iter().any(|a| {
        b.iter()
            .any(|b| a.name == b.name || a.name.is_empty() || b.name.is_empty())
    })
}

impl Write {
    /// What it puts into slots, and what it takes out of the world: the slots' items, or the
    /// entity it removes.
    fn moves(&self) -> Option<(&[Carried], &[Carried])> {
        let taken = self.take.as_ref()?;
        match (&taken.moved, &taken.take, &taken.carried) {
            (Some(moved), _, _) => Some((&moved.puts, &moved.takes)),
            (None, Take::Entity(_), Some(carried)) => Some((&[], carried)),
            _ => None,
        }
    }

    /// Whether it writes slots, whose changes by the game its guard finds.
    pub(super) fn moves_slots(&self) -> bool {
        self.take.as_ref().is_some_and(|t| t.moved.is_some())
    }

    /// Whether later writes of the callback were made with its change in view.
    pub(super) fn was_seen(&self) -> bool {
        let moved = self.take.as_ref().and_then(|t| t.moved.as_ref());
        moved.is_none_or(|m| m.seen)
    }
}

/// The first of `writes` to the slots of `player` that moves items to or from a place `world` cannot
/// write now, by its order number ([`WriteBehind::apply_to_player`]).
pub(super) fn first_split(world: &dyn World, writes: &[Write], player: SlotsOf) -> Option<u64> {
    let away = |w: &&Write| w.slots_of() != Some(player) && !world.writes_now(&w.subject);
    let away: Vec<&Write> = writes.iter().filter(away).collect();
    let split = |w: &&Write| {
        let Some((puts, takes)) = w.moves() else {
            return false;
        };
        away.iter()
            .filter(|other| other.callback() == w.callback())
            .filter_map(|other| other.moves())
            .any(|(other_puts, other_takes)| share(puts, other_takes) || share(takes, other_puts))
    };
    let own = writes.iter().filter(|w| w.slots_of() == Some(player));
    own.filter(|_| !away.is_empty()).find(split).map(|w| w.seq)
}

impl TooLate {
    /// Drops the slot writes of `writes` whose slots the game changed, and what moves the same
    /// items, before any of the writes applies.
    pub(super) fn note_slots(&mut self, world: &dyn World, writes: &mut Vec<Write>) {
        let none = FxHashSet::default();
        loop {
            let before = writes.len();
            writes.retain(|write| {
                if write.moves_slots()
                    && let Some(aspect) = super::game_changed(write, world, &none, &self.lost)
                {
                    self.refuse(write, Some(aspect));
                    return false;
                }
                !self.refuse_linked(write)
            });
            if writes.len() == before {
                return;
            }
        }
    }

    /// Drops `write` if it moves the items of a dropped write of its callback.
    pub(super) fn refuse_linked(&mut self, write: &Write) -> bool {
        if self.barred.is_empty() {
            return false;
        }
        let Some((puts, takes)) = write.moves() else {
            return false;
        };
        let callback = write.callback();
        let linked = self.barred.iter().any(|(c, barred)| {
            *c == callback
                && matches!(barred, Barred::Slots { elsewhere, missing }
                    if share(puts, elsewhere) || share(takes, missing))
        });
        if linked {
            self.refuse(write, None);
        }
        linked
    }

    /// Notes that `write` is dropped: the game changed `changed`, or it moves the items of a
    /// write dropped before.
    pub(super) fn refuse(&mut self, write: &Write, changed: Option<&Aspect>) {
        let (plugin, call) = (plugin_name(write.plugin()), call_name(write.call));
        match changed {
            Some(aspect) => log::error!(
                "Plugin {plugin}: the game changed {aspect:?} after the plugin's write in an event \
                 ({call}); the write was dropped, the game's change stays"
            ),
            None => log::error!(
                "Plugin {plugin}: a write of an event ({call}) was dropped as well: it moves the \
                 items of the one before"
            ),
        }
        self.lost.extend(write.guard.iter().map(|(a, _)| a.clone()));
        let Some((puts, takes)) = write.moves() else {
            return;
        };
        let moved = write.take.as_ref().and_then(|t| t.moved.as_ref());
        let elsewhere = moved.map_or(takes, |m| &m.held).to_vec();
        let missing = puts.to_vec();
        self.barred
            .push((write.callback(), Barred::Slots { elsewhere, missing }));
    }

    /// Notes that the game changed a block before the plugin's write of `callback` broke it: its
    /// drops may lie there already.
    pub(super) fn block_changed(&mut self, callback: u64) {
        let barred = Barred::Slots {
            elsewhere: vec![anything()],
            missing: Vec::new(),
        };
        self.barred.push((callback, barred));
    }
}
