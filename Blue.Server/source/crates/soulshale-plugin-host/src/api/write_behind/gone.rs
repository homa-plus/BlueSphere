//! The transfer guard of a removal: a plugin removed an entity in an event, and the rest of the
//! step took the entity out of the world before the removal applied.
//!
//! On Paper the plugin's removal came first and everything it did after it stays. Here the same
//! holds, but nothing the game made of the entity (an item in a hopper, a landed block, the drops
//! of a vehicle) may exist a second time: of the callback's writes before and after the removal,
//! only what would hand it out again is dropped. A write an event could make at once waits for the
//! removal it copies, also for one that may still come ([`WriteBehind::holds_back`]).

use soulshale_abi::{PluginId, Uuid};

use super::super::{Subject, World};
use super::refused::Moved;
use super::{Aspect, QueuedWrite, Seen, Take, Write, WriteBehind, WriteCall};

/// What the game left of an entity it took out of the world in a step ([`super::super::Owned::remains`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remains {
    /// Nothing: it hit something, exploded, or a plugin removed it.
    Nothing,
    /// This many of its item, which a player took although a plugin removed the entity.
    Count(i32),
    /// What it was or carried may be somewhere else now: picked up, merged, landed, dropped.
    Elsewhere,
}

/// An item, block or entity type an entity is or carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    /// Its name.
    pub name: String,
    /// The stamp of an item's data, which a copy of it has too; `None` when the game chooses the
    /// data (the item of a block or a vehicle).
    pub data: Option<u64>,
    /// How many.
    pub count: i32,
}

/// What a write hands out again of something carried ([`super::super::Owned::copies`]).
#[derive(Default)]
pub struct Copies {
    /// The names of the copies; empty when there are none.
    pub names: Vec<String>,
    /// The write without the copies, when something else of it is left.
    pub rest: Option<QueuedWrite>,
    /// The slots and blocks it writes.
    pub touched: Vec<Aspect>,
}

/// What a taking write takes, noted when the plugin makes the write.
pub(super) struct Taken {
    pub(super) take: Take,
    /// The stamp of its subject then; `None` for an entity the plugin removed at once
    /// ([`WriteBehind::note_removed`]).
    pub(super) stamp: Option<u64>,
    /// For an entity what it was and carried ([`super::super::Owned::carried`]); `None` when the
    /// world cannot tell.
    pub(super) carried: Option<Vec<Carried>>,
    /// What the game took of that while the entity stayed (a hopper that took a part of a stack).
    pub(super) parts: Vec<Carried>,
    /// For slots what the write moves ([`super::refused`]); their guard finds the game's changes.
    pub(super) moved: Option<Moved>,
}

impl std::fmt::Debug for Copies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copies")
            .field("names", &self.names)
            .field("rest", &self.rest.is_some())
            .field("touched", &self.touched)
            .finish()
    }
}

impl Taken {
    pub(super) fn new(world: &dyn World, take: Take, stamp: u64) -> Taken {
        let carried = matches!(take, Take::Entity(_))
            .then(|| world.carried(&take))
            .flatten();
        Taken {
            take,
            stamp: Some(stamp),
            carried,
            parts: Vec::new(),
            moved: None,
        }
    }

    /// Whether its subject is as it was then.
    pub(super) fn unchanged(&self, world: &dyn World) -> bool {
        self.stamp.is_some() && world.stamp(&self.take) == self.stamp
    }

    /// Notes what the game took of the entity since this was noted, before writes that wait
    /// apply; `false` for `game` when a plugin's write changed it, not the game.
    pub(super) fn settle(&mut self, world: &dyn World, game: bool) {
        if self.carried.is_none() || !self.unchanged(world) {
            return;
        }
        let (Take::Entity(_), Some(before)) = (&self.take, &mut self.carried) else {
            return;
        };
        let Some(now) = world.carried(&self.take) else {
            return;
        };
        if game {
            for was in before.iter() {
                let left = now
                    .iter()
                    .find(|c| c.name == was.name && c.data == was.data);
                let count = was.count.saturating_sub(left.map_or(0, |c| c.count));
                if count > 0 {
                    self.parts.push(Carried {
                        count,
                        ..was.clone()
                    });
                }
            }
        }
        *before = now;
    }

    /// What of the entity the game made something of, which the callback that removed it may not
    /// hand out: `None` when that is not known.
    fn elsewhere(&mut self, world: &dyn World) -> Option<Vec<Carried>> {
        let Take::Entity(entity) = &self.take else {
            return None;
        };
        let parts = std::mem::take(&mut self.parts);
        match (world.remains(*entity), self.carried.take()) {
            (Some(Remains::Nothing), _) => Some(parts),
            (None, _) if self.stamp.is_none() => Some(parts),
            (Some(Remains::Count(took)), Some(mut carried)) => {
                for c in &mut carried {
                    c.count = c.count.min(took);
                }
                Some(carried)
            }
            (Some(Remains::Elsewhere), Some(mut carried)) => {
                carried.extend(parts);
                Some(carried)
            }
            _ => None,
        }
    }
}

/// What a callback may no longer write after the game took what it was about to take.
pub(super) enum Barred {
    /// Any write.
    All,
    /// Of a dropped write to slots, or of a block: what hands out the items that are `elsewhere`,
    /// and what takes away those the write did not put anywhere, `missing` now
    /// ([`super::refused`]).
    Slots {
        elsewhere: Vec<Carried>,
        missing: Vec<Carried>,
    },
    /// What hands out these, as often as they were there. Writes to the entity they were do not.
    Copies(Uuid, Vec<Carried>),
}

/// The callbacks with a taking write that came too late. It lasts as long as writes wait: a
/// callback's later writes may apply at a later apply point.
#[derive(Default)]
pub(super) struct TooLate {
    pub(super) barred: Vec<(u64, Barred)>,
    /// What the game changed before a dropped write: later writes of it lose to the game as well.
    pub(super) lost: rustc_hash::FxHashSet<Aspect>,
}

impl TooLate {
    /// Notes what the game took of the entities `writes` remove, before any of them applies: a
    /// callback may have handed out copies before the removal as well as after it. A removal of an
    /// entity the game took is done.
    pub(super) fn note(&mut self, world: &dyn World, writes: &mut Vec<Write>) {
        writes.retain_mut(|write| {
            let callback = write.callback();
            let Some(taken) = &mut write.take else {
                return true;
            };
            let Take::Entity(entity) = taken.take else {
                return true;
            };
            if taken.unchanged(world) {
                self.copies(callback, entity, std::mem::take(&mut taken.parts));
                return true;
            }
            // What is not known bars only the writes after it ([`TooLate::add`]).
            let carried = taken.carried.clone();
            if let Some(copies) = taken.elsewhere(world) {
                self.copies(callback, entity, copies);
                return false;
            }
            taken.carried = carried;
            true
        });
        self.note_slots(world, writes);
    }

    /// Whether `write` may not apply. A write that hands out copies and something else goes on
    /// without the copies.
    pub(super) fn bars(&mut self, world: &dyn World, write: &mut Write) -> bool {
        if self.barred.is_empty() {
            return false;
        }
        if self.refuse_linked(write) {
            return true;
        }
        let callback = write.callback();
        let slots = write.moves_slots();
        let mut copied = false;
        for (_, barred) in self.barred.iter_mut().filter(|(c, _)| *c == callback) {
            let carried = match barred {
                Barred::All => return true,
                Barred::Copies(entity, carried) => {
                    if matches!(write.subject, Subject::Entity(e) if e.to_u128() == entity.to_u128())
                    {
                        continue;
                    }
                    carried
                }
                // What it moves between slots was looked at above.
                Barred::Slots { .. } if slots => continue,
                Barred::Slots { elsewhere, .. } => elsewhere,
            };
            let copies = world.copies(&mut *write.apply, carried);
            if copies.names.is_empty() {
                continue;
            }
            log::error!(
                "Plugin {}: it handed out again in an event what the game had taken or used ({}); \
                 the copy was dropped",
                super::plugin_name(write.plugin()),
                copies.names.join(", ")
            );
            let Some(rest) = copies.rest else {
                copied = true;
                break;
            };
            write.apply = rest;
        }
        if copied && slots {
            // What it takes out of its slots stays there.
            self.refuse(write, None);
        }
        copied
    }

    /// Notes that the game changed what `taken` takes before the write of `callback` applied.
    pub(super) fn add(
        &mut self,
        world: &dyn World,
        plugin: PluginId,
        callback: u64,
        mut taken: Taken,
    ) {
        if let Take::Entity(entity) = taken.take
            && let Some(copies) = taken.elsewhere(world)
        {
            self.copies(callback, entity, copies);
            return;
        }
        if let Take::Block(..) = taken.take {
            log::error!(
                "Plugin {}: the game changed {:?} before the plugin's write of an event broke it; \
                 the write was dropped, and so is what hands out items after it",
                super::plugin_name(plugin),
                taken.take
            );
            self.block_changed(callback);
            return;
        }
        log::error!(
            "Plugin {}: an event changed {:?} in the world before the plugin's write applied; the \
             write and the rest of the plugin's writes of that event were dropped",
            super::plugin_name(plugin),
            taken.take
        );
        self.barred.push((callback, Barred::All));
    }

    fn copies(&mut self, callback: u64, entity: Uuid, copies: Vec<Carried>) {
        if !copies.is_empty() {
            self.barred.push((callback, Barred::Copies(entity, copies)));
        }
    }

    pub(super) fn clear(&mut self) {
        self.barred.clear();
        self.lost.clear();
    }
}

/// Whether `take` removes an entity whose removal waits already: the second removal is checked as
/// the first, and so is what its callback hands out.
pub(super) fn removal_waits(queue: &WriteBehind, take: &Take) -> bool {
    matches!(take, Take::Entity(entity) if queue.removal_waits(entity.to_u128()))
}

impl WriteBehind {
    /// Whether a plugin's removal of the entity waits: on Paper it is gone already, so nothing
    /// may take it or ask plugins about it again.
    pub fn removal_waits(&self, entity: u128) -> bool {
        self.seen(&Aspect::Location(entity), |seen| {
            matches!(seen, Seen::Removed)
        })
        .unwrap_or(false)
    }

    /// Notes that the calling callback removed `entity`, which `carried` this, at once: what it
    /// hands out later is checked at the apply point against what the game took all the same.
    pub fn note_removed(&self, entity: Uuid, carried: Vec<Carried>) {
        let taken = Taken {
            take: Take::Entity(entity),
            stamp: None,
            carried: Some(carried),
            parts: Vec::new(),
            moved: None,
        };
        let (subject, apply) = (
            Subject::Entity(entity),
            Box::new(|_: &mut dyn World| Ok(())),
        );
        self.push_guarded(
            "",
            subject,
            Some(taken),
            (Vec::new(), Vec::new()),
            Vec::new(),
            apply,
        );
    }

    /// Whether the calling callback removed `take` already, and that removal waits.
    pub(super) fn removed_already(&self, take: Option<&Take>) -> bool {
        let Some(Take::Entity(entity)) = take.filter(|_| self.is_pending()) else {
            return false;
        };
        let callback = calling_callback();
        self.lock().writes.iter().any(|w| {
            w.callback() == callback
                && matches!(&w.take, Some(Taken { take: Take::Entity(e), .. }) if e.to_u128() == entity.to_u128())
        })
    }

    /// Whether `write` to `subject`, which the calling callback could make at once, has to wait: it
    /// hands out what an entity carried whose removal by the same callback waits, or the entity the
    /// game takes after the event ([`super::super::Owned::taking`]), which the callback may still
    /// remove. Only the next apply point knows whether the game took that entity. A write over a
    /// slot or block that one of those writes waits for waits behind it.
    pub fn holds_back(
        &self,
        world: &dyn World,
        subject: &Subject,
        write: &mut WriteCall<'_>,
    ) -> bool {
        let taking = world.taking();
        // The game reads what the acting player holds right after the event: its writes are at once.
        if (!self.is_pending() && taking.is_none())
            || matches!(subject, Subject::Entity(e) if world.lends_player(*e))
        {
            return false;
        }
        let callback = calling_callback();
        let queue = self.lock();
        let waiting: &[_] = if queue.carries { &queue.writes } else { &[] };
        let mut carried: Vec<Carried> = waiting
            .iter()
            .filter(|w| w.callback() == callback)
            .filter_map(|w| w.take.as_ref()?.carried.as_ref())
            .flatten()
            .cloned()
            .collect();
        drop(queue);
        carried.extend(
            taking
                .and_then(|e| world.carried(&Take::Entity(e)))
                .unwrap_or_default(),
        );
        if carried.is_empty() {
            return false;
        }
        let copies = world.copies(write, &mut carried);
        !copies.names.is_empty() || copies.touched.iter().any(|aspect| self.changed(aspect))
    }
}

/// The number of the calling callback.
fn calling_callback() -> u64 {
    crate::context::calling_callback().map_or(0, |caller| caller.callback)
}
