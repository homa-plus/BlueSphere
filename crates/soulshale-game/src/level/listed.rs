//! Entities a plugin adds from a list of saved ones.

use soulshale_nbt::Compound;
use soulshale_world::entity::EntityId;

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
}
