//! Writes to the slots of a player that uses an item in the same step (eats, throws, places it).
//!
//! On Paper a handler that writes the slot of the used item puts another stack there, and the game
//! uses up the stack object that lies in no slot any more: the write stays. Here the write waits,
//! so the game uses up what the slot still holds and the write replaces that at the apply point.
//! The world tells when a use starts and ends ([`WriteBehind::begin_use`],
//! [`WriteBehind::end_use`]). Less of the same item in the slot, or nothing, is the use of that
//! item and no change by the game: a handler that copied the stack and cleared the slot has it
//! once. Another item in the slot still drops the write, and so does everything outside a use (a
//! stack dropped, moved or thrown to be picked up again).

use std::sync::atomic::Ordering;

use rustc_hash::FxHashSet;
use soulshale_abi::Uuid;

use super::super::World;
use super::{Aspect, Carried, Write, WriteBehind, overlay};

/// What a slot held that its player was using when the write was made.
pub(super) struct Used {
    /// The place of the slot in [`Write::guard`].
    slot: usize,
    item: Carried,
}

/// What the slot `aspect` holds in `world`: its item first, then what that holds.
fn held(world: &dyn World, aspect: &Aspect) -> Option<Vec<Carried>> {
    world.carried(&aspect.slot(world.handle())?)
}

/// The slots of `guard` whose player uses an item now, with what they hold.
pub(super) fn slots(
    using: &FxHashSet<u128>,
    world: &dyn World,
    guard: &[(Aspect, Option<u64>)],
) -> Vec<Used> {
    if using.is_empty() {
        return Vec::new();
    }
    guard
        .iter()
        .enumerate()
        .filter(|(_, (aspect, base))| {
            base.is_some() && aspect.slot_owner().is_some_and(|e| using.contains(&e))
        })
        .filter_map(|(slot, (aspect, _))| {
            let item = held(world, aspect)?.into_iter().next()?;
            Some(Used { slot, item })
        })
        .collect()
}

impl Write {
    /// Takes what a use left of the items in the slots of the players `using` one as unchanged.
    fn settle_use(&mut self, using: &FxHashSet<u128>, world: &dyn World) {
        let guard = &mut self.guard;
        self.used.retain_mut(|used| {
            let Some((aspect, base)) = guard.get_mut(used.slot) else {
                return false;
            };
            if !aspect.slot_owner().is_some_and(|e| using.contains(&e)) {
                return true;
            }
            let now = overlay::aspect_stamp(world, aspect);
            if now == *base {
                return true;
            }
            let (Some(_), Some(left)) = (now, held(world, aspect)) else {
                return true;
            };
            match left.into_iter().next() {
                None => {}
                Some(left) if left.name == used.item.name && left.count <= used.item.count => {
                    used.item = left;
                }
                Some(_) => return false,
            }
            *base = now;
            true
        });
    }
}

/// [`Write::settle_use`] of each of `writes`.
pub(super) fn settle(writes: &mut [Write], using: &FxHashSet<u128>, world: &dyn World) {
    if using.is_empty() {
        return;
    }
    for write in writes {
        write.settle_use(using, world);
    }
}

impl WriteBehind {
    /// `player` starts to use an item: until [`Self::end_use`], what is used of a stack is no
    /// change of its slot.
    pub fn begin_use(&self, player: Uuid) {
        self.lock().using.insert(player.to_u128());
    }

    /// The use of `player` ended; `world` holds what it left. Without a `world` the item left the
    /// slot whole and exists elsewhere (a thrown trident): the writes to its slot come too late.
    pub fn end_use(&self, player: Uuid, world: Option<&dyn World>) {
        let mut queue = self.lock();
        let queue = &mut *queue;
        if !queue.using.remove(&player.to_u128()) || !self.pending.load(Ordering::Relaxed) {
            return;
        }
        if let Some(world) = world {
            let using = FxHashSet::from_iter([player.to_u128()]);
            settle(&mut queue.writes, &using, world);
        }
    }
}
