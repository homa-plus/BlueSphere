//! Entities a plugin adds from a list of saved ones.

use soulshale_nbt::Compound;
use soulshale_world::entity::{EntityFlags, EntityId};

use super::Level;

/// What became of an entity of a list ([`Level::add_listed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listed {
    /// It is in the world.
    Added(EntityId),
    /// A plugin cancelled its spawn or removed it in the event.
    Cancelled,
    /// Its data makes no entity.
    Refused,
}

impl Level {
    /// Loads a saved entity without passengers, as a chunk does (no `finalizeSpawn`), and adds it
    /// as a new one: its spawn event fires with `reason`. Its data has a `UUID` no entity has.
    pub fn add_listed(&mut self, nbt: Compound, reason: u32) -> Listed {
        let mut loaded = Vec::new();
        let Some(Some(id)) = self.load_with_passengers(nbt, &mut loaded, false, false) else {
            return Listed::Refused;
        };
        if self.spawned(id, reason, 0) && self.entities.store.contains(id) {
            return Listed::Added(id);
        }
        self.entity_nbt.remove(&id);
        Listed::Cancelled
    }
    /// Lets `rider` ride `vehicle` as [`Level::load_entity`] does with stored passengers
    /// (`startRiding(vehicle, true, false)`): no event, nobody gets off again. The caller sends the
    /// passengers ([`crate::riding::send_passengers`]) once all are on. Whether it rides; not if a
    /// handler of the spawns removed one of them or let them ride otherwise.
    pub fn seat_listed(&mut self, rider: EntityId, vehicle: EntityId) -> bool {
        let gone = |id| !self.entities.store.contains(id) || self.entities.store.detached(id);
        if gone(rider) || gone(vehicle) || self.entities.vehicle_of(rider).is_some() {
            return false;
        }
        // No loops: the vehicle must not ride the rider.
        let mut up = Some(vehicle);
        while let Some(v) = up {
            if v == rider {
                return false;
            }
            up = self.entities.vehicle_of(v);
        }
        self.entities.add_passenger(rider, vehicle, false);
        if let Some(mut e) = self.entities.store.get_mut(rider) {
            e.set_flags(EntityFlags::PASSENGER, true);
        }
        true
    }
}
