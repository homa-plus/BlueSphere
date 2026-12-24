//! The removal of an entity that is destroyed (`Entity.setRemoved` with a `KILLED` or
//! `DISCARDED` reason): what plugins see of it, then the entity goes.

use soulshale_data::entity::ids;
use soulshale_world::entity::{EntityId, Removed};

use super::Entities;

impl Entities {
    /// [`Entities::despawn_for`] where the `level` these entities are lent out of is at hand:
    /// the exit events of the entity and its passengers read its blocks.
    pub fn despawn_in(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
        cause: u32,
    ) -> Option<Removed> {
        if self.store.detached(id) {
            return None;
        }
        self.set_removed(level, id, cause);
        self.take_out(id)
    }

    /// `Entity.setRemoved` up to the removal itself: the removal event, then the exit events of
    /// the entity and its passengers. A handler of those that removes the entity again takes it
    /// out at once; that second removal is recorded no second time.
    fn set_removed(&mut self, level: Option<&crate::state::Level>, id: EntityId, cause: u32) {
        if self.removing.contains(&id) {
            if let Some(e) = self.store.get(id) {
                let (uuid, kind) = (e.uuid(), e.kind().name());
                crate::gameplay_actions::removed_again(self, uuid, kind, cause);
            }
            crate::riding::leave_removed(self, level, id);
            return;
        }
        self.record_removal(level, id, cause);
        self.note_remains(id, !self.leaves_nothing(id, cause));
        if self.vehicle_of(id).is_none() && self.passengers_of(id).is_empty() {
            return;
        }
        self.removing.push(id);
        crate::riding::leave_removed(self, level, id);
        self.removing.retain(|&r| r != id);
    }

    /// Whether nothing of an entity removed for `cause` goes anywhere: it hit something or exploded,
    /// or a plugin removed it. A projectile becomes an item only when it is picked up
    /// (`PICKUP`); one that drops itself notes it before ([`Entities::note_remains`]).
    fn leaves_nothing(&self, id: EntityId, cause: u32) -> bool {
        use crate::gameplay_actions::remove_cause::{
            DESPAWN, DISCARD, EXPLODE, HIT, OUT_OF_WORLD, PLUGIN,
        };
        matches!(cause, HIT | EXPLODE | PLUGIN)
            || matches!(cause, DISCARD | DESPAWN | OUT_OF_WORLD) && self.is_projectile(id)
    }

    /// Notes whether something of the entity `id`, which goes now, is `elsewhere`: an item, a
    /// block, in a container. The first note counts.
    pub(crate) fn note_remains(&mut self, id: EntityId, elsewhere: bool) {
        if self.hooks.0.is_some()
            && let Some(e) = self.store.get(id)
        {
            let left = if elsewhere { i32::MAX } else { 0 };
            self.remains.push((e.uuid(), left));
        }
    }

    /// Notes that a player took `count` of the item entity `uuid` although a plugin removed it.
    pub fn note_picked_up(&mut self, uuid: u128, count: i32) {
        if let Some(noted) = self.remains.iter_mut().find(|(gone, _)| *gone == uuid) {
            noted.1 = count;
        }
    }

    /// How much of the entity `uuid`, destroyed since [`Entities::forget_remains`], is elsewhere
    /// now: 0 for nothing, a count of its item, or `i32::MAX` for anything it was or carried;
    /// `None` for an entity that was not destroyed.
    pub fn remains(&self, uuid: u128) -> Option<i32> {
        let noted = self.remains.iter().find(|(gone, _)| *gone == uuid)?;
        Some(noted.1)
    }

    /// Forgets the destroyed entities of [`Entities::remains`]: no plugin write waits.
    pub fn forget_remains(&mut self) {
        self.remains.clear();
    }

    /// `setRemoved(UNLOADED_WITH_PLAYER)` of the vehicle `stack` saved with its player, what rides
    /// an entity before it: each one's removal event, then the exit events of its passengers.
    pub(crate) fn unload_with_player(&mut self, level: &crate::state::Level, stack: &[EntityId]) {
        for &id in stack {
            // A handler may have removed it.
            if !self.store.contains(id) || self.store.detached(id) {
                continue;
            }
            self.note_gone(id);
            let cause = crate::gameplay_actions::remove_cause::PLAYER_QUIT;
            crate::gameplay_actions::removed_from_world(self, Some(level), id, cause);
            self.removing.push(id);
            crate::riding::eject_from_removed(self, Some(level), id, false);
        }
        for &id in stack {
            self.removing.retain(|&r| r != id);
            self.take_out(id);
        }
    }

    /// Discard a non-player immediately. The ticking mob's (or held entity's, [`Self::hold`])
    /// accessors require its row until the current call unwinds, even after it has left the
    /// world.
    pub fn remove_by_plugin(&mut self, id: EntityId) -> bool {
        self.remove_by_plugin_in(None, id)
    }

    /// [`Entities::remove_by_plugin`] where the `level` these entities are lent out of is at
    /// hand, as in an event that lends them ([`Entities::despawn_in`]).
    pub fn remove_by_plugin_in(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
    ) -> bool {
        if self.store.detached(id) || self.store.loc(id).is_none_or(|loc| loc.kind == ids::PLAYER) {
            return false;
        }
        let cause = crate::gameplay_actions::remove_cause::PLUGIN;
        self.spill_contents(id);
        if self.ticking_mob != Some(id) {
            self.despawn_in(level, id, cause);
            return true;
        }
        if let Some(mob) = self.mob_mut(id) {
            mob.removed = true;
        }
        self.set_removed(level, id, cause);
        self.unlink(id);
        self.store.detach_ticking_mob(id);
        true
    }
}
