//! The transfer guard of a removal: a plugin removed an entity in an event, and the rest of the
//! step took the entity out of the world before the removal applied.
//!
//! On Paper the plugin's removal came first and everything it did after it stays. Here the same
//! holds, but nothing the game made of the entity (an item in a hopper, a landed block, the drops
//! of a vehicle) may exist a second time: only the later writes of the callback that would hand
//! it out again are dropped.

use soulshale_abi::PluginId;

use super::super::World;
use super::{QueuedWrite, Take};

/// What the game left of an entity it took out of the world in a step ([`super::super::Owned::remains`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remains {
    /// Nothing: it hit something, exploded, or a plugin removed it.
    Nothing,
    /// What it was or carried may be somewhere else now: picked up, merged, landed, dropped.
    Elsewhere,
}

/// What a taking write takes, noted when the plugin makes the write.
pub(super) struct Taken {
    pub(super) take: Take,
    /// The stamp of its subject then.
    pub(super) stamp: u64,
    /// For an entity what it was and carried ([`super::super::Owned::carried`]); `None` when the
    /// world cannot tell.
    pub(super) carried: Option<Vec<String>>,
}

impl Taken {
    pub(super) fn new(world: &dyn World, take: Take, stamp: u64) -> Taken {
        let carried = match &take {
            Take::Entity(entity) => world.carried(*entity),
            _ => None,
        };
        Taken {
            take,
            stamp,
            carried,
        }
    }
}

/// What a callback may no longer write after the game took what it was about to take.
enum Barred {
    /// Any write.
    All,
    /// Writes that hand out one of these.
    Copies(Vec<String>),
}

/// The callbacks with a taking write that came too late. It lasts as long as writes wait: a
/// callback's later writes may apply at a later apply point.
#[derive(Default)]
pub(super) struct TooLate(Vec<(u64, Barred)>);

impl TooLate {
    /// Whether `write` of `callback` may not apply.
    pub(super) fn bars(
        &self,
        world: &dyn World,
        plugin: PluginId,
        callback: u64,
        write: &mut QueuedWrite,
    ) -> bool {
        self.0
            .iter()
            .filter(|(c, _)| *c == callback)
            .any(|(_, barred)| match barred {
                Barred::All => true,
                Barred::Copies(carried) => {
                    let copies = world.hands_out(write, carried);
                    if copies {
                        log::error!(
                            "Plugin {}: it removed an entity in an event and handed out again what \
                             the game had made of it ({}); that write was dropped",
                            super::plugin_name(plugin),
                            carried.join(", ")
                        );
                    }
                    copies
                }
            })
    }

    /// Notes that the game changed what `taken` takes before the write of `callback` applied.
    pub(super) fn add(&mut self, world: &dyn World, plugin: PluginId, callback: u64, taken: Taken) {
        let remains = match &taken.take {
            Take::Entity(entity) => world.remains(*entity),
            _ => None,
        };
        let barred = match (remains, taken.carried) {
            (Some(Remains::Nothing), _) => return,
            (Some(Remains::Elsewhere), Some(carried)) => Barred::Copies(carried),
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
        self.0.push((callback, barred));
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

/// Whether `take` removes an entity whose removal waits already: the second removal is checked as
/// the first, and so is what its callback hands out.
pub(super) fn removal_waits(queue: &super::WriteBehind, take: &Take) -> bool {
    matches!(take, Take::Entity(_))
        && queue
            .seen(&take.aspect(), |seen| matches!(seen, super::Seen::Removed))
            .unwrap_or(false)
}
