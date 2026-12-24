//! The menus over the slots of players that respawned: those of other worlds hang on the player
//! that died until the server's common phase hands them over
//! ([`crate::server`]'s remote menus).

use std::sync::{Arc, Mutex, PoisonError};

use soulshale_abi::WorldHandle;
use soulshale_game::menu::remote::{Binding, follow};
use soulshale_world::entity::EntityId;

use crate::global::Global;
use crate::world::{ServerWorld, WorldId};

/// A player that died in `from` and respawned in `to`.
pub(crate) struct Respawned {
    pub(crate) from: (WorldHandle, EntityId),
    pub(crate) to: (WorldHandle, EntityId),
    /// The menus of `from` that showed its slots, when `to` is another world.
    pub(crate) parked: Vec<Binding>,
}

/// The respawns the server has not looked at yet. Filled by the world a player respawns in,
/// emptied by the server's common phase.
#[derive(Default, Clone)]
pub(crate) struct Respawns(Arc<Mutex<Vec<Respawned>>>);

impl std::fmt::Debug for Respawns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Respawns").finish_non_exhaustive()
    }
}

impl Respawns {
    /// Takes them all, in the order they happened.
    pub(crate) fn take(&self) -> Vec<Respawned> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn push(&self, respawned: Respawned) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(respawned);
    }
}

/// The player a death left, whose menus go over to the one that respawns.
pub(super) struct Died {
    pub(super) id: EntityId,
    pub(super) parked: Vec<Binding>,
}

impl ServerWorld {
    /// The player `died` of the world `from` is `id` of this one now.
    pub(super) fn hand_over_menus(
        &mut self,
        global: &Global,
        from: WorldId,
        died: Died,
        id: EntityId,
    ) {
        if from == self.id {
            follow(&mut self.level, died.id, id);
        }
        let handle = |world: WorldId| {
            let generation = global.world.dimensions.generation(world)?;
            Some(WorldHandle {
                index: u32::from(world.0),
                generation,
            })
        };
        if let (Some(from), Some(to)) = (handle(from), handle(self.id)) {
            global.respawns.push(Respawned {
                from: (from, died.id),
                to: (to, id),
                parked: died.parked,
            });
        }
    }
}
