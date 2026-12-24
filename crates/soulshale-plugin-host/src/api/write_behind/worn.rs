//! Writes to the slot of an item that loses durability in the event they are made in.
//!
//! On Paper the item of the damage event is the stack object of the slot: a handler that writes
//! the slot puts another stack there, which keeps its durability, and the old one wears (and
//! breaks) in no slot. Here the write waits, so the item in the slot wears first and the write
//! replaces it at the apply point. The world names the item before the event
//! ([`WriteBehind::begin_wear`]) and what is left of it after it ([`WriteBehind::end_wear`]):
//! exactly that in the slot counts as unchanged. Anything else the game made of the slot (the item
//! dropped, thrown or moved) still drops the write, so no item is handed out twice.

use soulshale_abi::Uuid;

use super::super::World;
use super::{Aspect, Take, WriteBehind, overlay};

/// An item about to lose durability: its owner and the stamp of its stack
/// ([`super::super::Owned::stamp`]).
#[derive(Clone, Copy, Debug)]
pub struct Wearing {
    /// The entity that holds or wears it.
    pub owner: Uuid,
    /// The stamp of a slot that holds it.
    pub stamp: u64,
}

impl Wearing {
    fn is_slot(self, aspect: &Aspect) -> bool {
        match aspect {
            Aspect::Slot(entity, _) => *entity == self.owner.to_u128(),
            Aspect::HolderSlot(holder, _) => holder.is_entity(self.owner),
            _ => false,
        }
    }
}

/// The stamp of slots from the stamps of each ([`Take::Slots`]).
pub fn slots_stamp(slots: impl IntoIterator<Item = u64>) -> u64 {
    slots
        .into_iter()
        .fold(0, |all, one| all.rotate_left(5) ^ one)
}

/// The stamps of the range `take` once the item `wearing` in one of its slots wears to `after`:
/// one for each slot that holds the same stack. Empty when the range is not as `accepted` says.
fn worn_ranges(
    world: &dyn World,
    take: &Take,
    accepted: impl Fn(u64) -> bool,
    wearing: Wearing,
    after: [u64; 2],
) -> Vec<u64> {
    let Take::Slots(holder, first, count) = take else {
        return Vec::new();
    };
    let slots: Option<Vec<u64>> = (0..*count)
        .map(|i| world.stamp(&Take::Slots(*holder, first.checked_add(i)?, 1)))
        .collect();
    let Some(slots) = slots.filter(|s| accepted(slots_stamp(s.iter().copied()))) else {
        return Vec::new();
    };
    let worn = |at: usize, after: u64| {
        slots_stamp(
            (slots.iter().enumerate()).map(|(i, stamp)| if i == at { after } else { *stamp }),
        )
    };
    (0..slots.len())
        .filter(|&i| slots[i] == wearing.stamp)
        .flat_map(|i| after.map(|after| worn(i, after)))
        .collect()
}

impl WriteBehind {
    /// The damage event of `wearing` starts; the item of an event around it, for
    /// [`WriteBehind::end_wear`].
    pub fn begin_wear(&self, wearing: Wearing) -> Option<Wearing> {
        self.lock().wearing.replace(wearing)
    }

    /// The damage event ended: the slot of its item will hold a stack of one of the stamps `after`
    /// in `world` (`None`: it stays as it is), which the waiting writes to the slot replace.
    /// `outer` is what [`WriteBehind::begin_wear`] answered.
    pub fn end_wear(&self, world: &dyn World, after: Option<[u64; 2]>, outer: Option<Wearing>) {
        let mut queue = self.lock();
        let Some(wearing) = std::mem::replace(&mut queue.wearing, outer) else {
            return;
        };
        let Some(after) = after.filter(|_| self.is_pending()) else {
            return;
        };
        for write in &mut queue.writes {
            for (aspect, base) in &write.guard {
                if wearing.is_slot(aspect)
                    && let Some(base) = *base
                    && overlay::aspect_stamp(world, aspect) == Some(wearing.stamp)
                    && (base == wearing.stamp
                        || write
                            .worn
                            .iter()
                            .any(|(a, w)| a == aspect && *w == wearing.stamp))
                {
                    write
                        .worn
                        .extend(after.map(|after| (aspect.clone(), after)));
                }
            }
            let Some(taken) = &mut write.take else {
                continue;
            };
            if !wearing.is_slot(&taken.take.aspect()) {
                continue;
            }
            let accepted = |stamp| taken.stamp == Some(stamp) || taken.worn.contains(&stamp);
            let more = match &taken.take {
                Take::Slot(..) if accepted(wearing.stamp) => after.to_vec(),
                take => worn_ranges(world, take, accepted, wearing, after),
            };
            taken.worn.extend(more);
        }
    }

    /// Whether a write of the stack `now`, which the slot `aspect` holds already, is a new stack
    /// for the item that loses durability in the event that runs.
    pub(super) fn replaces_worn(&self, aspect: &Aspect, now: Option<u64>) -> bool {
        self.lock()
            .wearing
            .is_some_and(|w| now == Some(w.stamp) && w.is_slot(aspect))
    }
}
