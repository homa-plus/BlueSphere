//! The transfer guard of a removal: a plugin removed an entity in an event, and the rest of the
//! step took the entity out of the world before the removal applied.
//!
//! On Paper the plugin's removal came first and everything it did after it stays. Here the same
//! holds, but nothing the game made of the entity (an item in a hopper, a landed block, the drops
//! of a vehicle) may exist a second time: of the later writes of the callback, only what would hand
//! it out again is dropped. A write an event could make at once waits for the removal it copies
//! ([`WriteBehind::holds_back`]).

use soulshale_abi::{PluginId, Uuid};

use super::super::{Subject, World};
use super::{Aspect, QueuedWrite, Seen, Take, WriteBehind, WriteCall};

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
}

impl std::fmt::Debug for Copies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copies")
            .field("names", &self.names)
            .field("rest", &self.rest.is_some())
            .finish()
    }
}

impl Taken {
    pub(super) fn new(world: &dyn World, take: Take, stamp: u64) -> Taken {
        let carried = match &take {
            Take::Entity(entity) => world.carried(*entity),
            _ => None,
        };
        Taken {
            take,
            stamp: Some(stamp),
            carried,
            parts: Vec::new(),
        }
    }

    /// Whether its subject is as it was then.
    pub(super) fn unchanged(&self, world: &dyn World) -> bool {
        self.stamp.is_some() && world.stamp(&self.take) == self.stamp
    }

    /// Notes what the game took of the entity since this was noted, before writes that wait
    /// apply; `false` for `game` when a plugin's write changed it, not the game.
    pub(super) fn settle(&mut self, world: &dyn World, game: bool) {
        if !self.unchanged(world) {
            return;
        }
        let (Take::Entity(entity), Some(before)) = (&self.take, &mut self.carried) else {
            return;
        };
        let Some(now) = world.carried(*entity) else {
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
}

/// What a callback may no longer write after the game took what it was about to take.
enum Barred {
    /// Any write.
    All,
    /// What hands out these, as often as they were there.
    Copies(Vec<Carried>),
}

/// The callbacks with a taking write that came too late. It lasts as long as writes wait: a
/// callback's later writes may apply at a later apply point.
#[derive(Default)]
pub(super) struct TooLate(Vec<(u64, Barred)>);

impl TooLate {
    /// Whether `write` of `callback` may not apply. A write that hands out copies and something else
    /// goes on without the copies.
    pub(super) fn bars(
        &mut self,
        world: &dyn World,
        plugin: PluginId,
        callback: u64,
        write: &mut QueuedWrite,
    ) -> bool {
        for (_, barred) in self.0.iter_mut().filter(|(c, _)| *c == callback) {
            let Barred::Copies(carried) = barred else {
                return true;
            };
            let copies = world.copies(&mut **write, carried);
            if copies.names.is_empty() {
                continue;
            }
            log::error!(
                "Plugin {}: it removed an entity in an event and handed out again what the game had \
                 made of it ({}); the copy was dropped",
                super::plugin_name(plugin),
                copies.names.join(", ")
            );
            match copies.rest {
                Some(rest) => *write = rest,
                None => return true,
            }
        }
        false
    }

    /// Notes that the game changed what `taken` takes before the write of `callback` applied.
    pub(super) fn add(&mut self, world: &dyn World, plugin: PluginId, callback: u64, taken: Taken) {
        let remains = match &taken.take {
            Take::Entity(entity) => world.remains(*entity),
            _ => None,
        };
        let barred = match (remains, taken.carried) {
            (Some(Remains::Nothing), _) => Barred::Copies(taken.parts),
            (None, _) if taken.stamp.is_none() => Barred::Copies(taken.parts),
            (Some(Remains::Count(took)), Some(mut carried)) => {
                for c in &mut carried {
                    c.count = c.count.min(took);
                }
                Barred::Copies(carried)
            }
            (Some(Remains::Elsewhere), Some(mut carried)) => {
                carried.extend(taken.parts);
                Barred::Copies(carried)
            }
            _ => {
                log::error!(
                    "Plugin {}: an event changed {:?} in the world before the plugin's write \
                     applied; the write and the rest of the plugin's writes of that event were \
                     dropped",
                    super::plugin_name(plugin),
                    taken.take
                );
                Barred::All
            }
        };
        self.push(callback, barred);
    }

    /// Notes what the game took of an entity that stayed, whose removal by `callback` applies now.
    pub(super) fn add_parts(&mut self, callback: u64, taken: &mut Taken) {
        let parts = std::mem::take(&mut taken.parts);
        self.push(callback, Barred::Copies(parts));
    }

    fn push(&mut self, callback: u64, barred: Barred) {
        if !matches!(&barred, Barred::Copies(copies) if copies.is_empty()) {
            self.0.push((callback, barred));
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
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
        };
        let (subject, apply) = (
            Subject::Entity(entity),
            Box::new(|_: &mut dyn World| Ok(())),
        );
        self.push_guarded("", subject, Some(taken), Vec::new(), Vec::new(), apply);
    }

    /// Whether `write` to `subject`, which the calling callback could make at once, has to wait: it
    /// hands out what an entity carried whose removal by the same callback waits. Only the next
    /// apply point knows whether the game took that entity.
    pub fn holds_back(
        &self,
        world: &dyn World,
        subject: &Subject,
        write: &mut WriteCall<'_>,
    ) -> bool {
        // The game reads what the acting player holds right after the event: its writes are at once.
        if !self.is_pending() || matches!(subject, Subject::Entity(e) if world.lends_player(*e)) {
            return false;
        }
        let callback = crate::context::calling_callback().map_or(0, |(_, callback)| callback);
        let mut carried: Vec<Carried> = self
            .lock()
            .writes
            .iter()
            .filter(|w| w.callback == callback)
            .filter_map(|w| w.take.as_ref()?.carried.as_ref())
            .flatten()
            .cloned()
            .collect();
        !carried.is_empty() && !world.copies(write, &mut carried).names.is_empty()
    }
}
