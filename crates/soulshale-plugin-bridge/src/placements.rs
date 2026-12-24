//! Templates plugins place in parts (`structures.place_begin`, `place_part`): the placements by
//! handle and the thread that plans them.
//!
//! Dupes: a placement is taken out while a part of it is placed and never copied, so no block,
//! block entity or entity of it is placed twice.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, PoisonError};

use soulshale_abi::WorldHandle;
use soulshale_game::block::Placement;
use soulshale_plugin_host::api::{Error, Result};
use soulshale_plugin_host::lockcheck::{CheckedMutex, CheckedMutexGuard};

/// The most placements all plugins hold at once: each keeps a record of its blocks.
const MAX_PLACEMENTS: usize = 256;

/// Plans a placement on its copy of the area.
pub(super) type Plan = Box<dyn FnOnce() -> Placement + Send>;

/// The placements plugins hold.
#[derive(Debug, Default)]
pub(super) struct Placements(Arc<Shared>);

#[derive(Debug)]
struct Shared(CheckedMutex<Held>);

impl Default for Shared {
    fn default() -> Self {
        Shared(CheckedMutex::new("structures.placements", Held::default()))
    }
}

#[derive(Default)]
struct Held {
    by_handle: HashMap<u64, Entry>,
    last: u64,
    queue: VecDeque<(u64, Plan)>,
    /// Whether the planning thread runs.
    planning: bool,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Held")
            .field("by_handle", &self.by_handle)
            .field("queued", &self.queue.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Entry {
    plugin: String,
    world: WorldHandle,
    state: State,
}

#[derive(Debug)]
enum State {
    /// Queued or being planned.
    Planning,
    /// Planned, with what is left to place (nothing once it is complete).
    Ready(Box<Placement>),
    /// A part of it is being placed.
    Placing,
    /// Its planning panicked.
    Failed,
}

fn missing() -> Error {
    Error::not_found("no such placement of the plugin")
}

impl Shared {
    fn lock(&self) -> CheckedMutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plans one placement after the other until none is queued.
    fn work(&self) {
        loop {
            let (handle, plan) = {
                let mut held = self.lock();
                let Some(next) = held.queue.pop_front() else {
                    held.planning = false;
                    return;
                };
                next
            };
            let state = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(plan)) {
                Ok(placement) => State::Ready(Box::new(placement)),
                Err(_) => State::Failed,
            };
            // A placement released meanwhile is gone.
            if let Some(entry) = self.lock().by_handle.get_mut(&handle) {
                entry.state = state;
            }
        }
    }
}

impl Placements {
    /// Holds a new placement and plans it with what `draft` makes, on a thread of its own.
    pub(super) fn begin(
        &self,
        plugin: &str,
        world: WorldHandle,
        draft: impl FnOnce() -> Result<Plan>,
    ) -> Result<u64> {
        if self.0.lock().by_handle.len() >= MAX_PLACEMENTS {
            return Err(Error::new(
                soulshale_abi::status::LIMIT,
                "too many structure templates are being placed",
            ));
        }
        let plan = draft()?;
        let mut held = self.0.lock();
        held.last += 1;
        let handle = held.last;
        let entry = Entry {
            plugin: plugin.to_owned(),
            world,
            state: State::Planning,
        };
        held.by_handle.insert(handle, entry);
        held.queue.push_back((handle, plan));
        if held.planning {
            return Ok(handle);
        }
        held.planning = true;
        drop(held);
        let shared = Arc::clone(&self.0);
        let spawned =
            soulshale_platform::thread::named("template-plan".to_owned()).spawn(move || {
                // Not worth more than the tick or generation.
                let _ = soulshale_platform::thread::set_class(
                    soulshale_platform::thread::ThreadClass::Nice(5),
                );
                shared.work();
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the planning of a structure template: {e}");
            self.0.work();
        }
        Ok(handle)
    }

    /// Takes a placement to place a part of it; `None` while it is being planned.
    /// [`Self::give_back`] ends the part.
    pub(super) fn take(
        &self,
        plugin: &str,
        world: WorldHandle,
        handle: u64,
    ) -> Result<Option<Box<Placement>>> {
        let mut held = self.0.lock();
        let entry = held
            .by_handle
            .get_mut(&handle)
            .filter(|e| e.plugin == plugin)
            .ok_or_else(missing)?;
        if (entry.world.index, entry.world.generation) != (world.index, world.generation) {
            return Err(Error::invalid("the placement is in another world"));
        }
        match std::mem::replace(&mut entry.state, State::Placing) {
            State::Ready(placement) => Ok(Some(placement)),
            State::Planning => {
                entry.state = State::Planning;
                Ok(None)
            }
            State::Placing => Err(Error::invalid("a part of the placement is being placed")),
            State::Failed => {
                entry.state = State::Failed;
                Err(Error::new(
                    soulshale_abi::status::ERROR,
                    "the placement could not be planned",
                ))
            }
        }
    }

    /// Puts back what is left of a placement.
    pub(super) fn give_back(&self, handle: u64, left: Box<Placement>) {
        // One a listener of the part released is gone.
        if let Some(entry) = self.0.lock().by_handle.get_mut(&handle) {
            entry.state = State::Ready(left);
        }
    }

    /// Frees a placement of the plugin.
    pub(super) fn release(&self, plugin: &str, handle: u64) -> Result<()> {
        let mut held = self.0.lock();
        if held
            .by_handle
            .get(&handle)
            .is_none_or(|e| e.plugin != plugin)
        {
            return Err(missing());
        }
        held.by_handle.remove(&handle);
        held.queue.retain(|(queued, _)| *queued != handle);
        Ok(())
    }

    /// Frees the placements of a disabled plugin.
    pub(super) fn plugin_disabled(&self, plugin: &str) {
        let mut held = self.0.lock();
        let Held {
            by_handle, queue, ..
        } = &mut *held;
        by_handle.retain(|_, e| e.plugin != plugin);
        queue.retain(|(handle, _)| by_handle.contains_key(handle));
    }
}

#[cfg(test)]
mod tests {
    use soulshale_base::BlockPos;
    use soulshale_data::block::ids;
    use soulshale_game::block::PlaceSettings;
    use soulshale_worldgen::template::StructureBlockInfo;
    use soulshale_worldgen::template::structure::StructureTemplate;

    use super::*;

    const WORLD: WorldHandle = WorldHandle {
        index: 0,
        generation: 1,
    };

    /// A placement belongs to its plugin and world, is planned beside the world and gone once
    /// it is released.
    #[test]
    fn a_placement_is_planned_placed_and_freed() {
        let mut level = crate::test_level::flat_level();
        let at = BlockPos::new(1, 0, 1);
        let blocks = [0, 1].map(|y| StructureBlockInfo {
            pos: BlockPos::new(0, y, 0),
            state: ids::STONE.default_state(),
            nbt: None,
        });
        let template = StructureTemplate::filled(BlockPos::new(1, 2, 1), blocks.into(), Vec::new());
        let placements = Placements::default();
        let handle = placements
            .begin("a", WORLD, || {
                let draft = level.draft_placement(&template, at, &PlaceSettings::default());
                let template = template.clone();
                Ok(Box::new(move || draft.plan(&template)))
            })
            .expect("a placement");
        assert!(placements.take("b", WORLD, handle).is_err());
        let elsewhere = WorldHandle { index: 1, ..WORLD };
        assert!(placements.take("a", elsewhere, handle).is_err());
        let mut planned = loop {
            if let Some(planned) = placements.take("a", WORLD, handle).expect("planning") {
                break planned;
            }
            std::thread::yield_now();
        };
        assert!(placements.take("a", WORLD, handle).is_err(), "taken once");
        assert!(!planned.place_part(&mut level, 1));
        placements.give_back(handle, planned);
        let mut planned = placements
            .take("a", WORLD, handle)
            .expect("held")
            .expect("planned");
        // The second block and the last step of both.
        assert!(planned.place_part(&mut level, 3));
        placements.give_back(handle, planned);
        assert_eq!(level.block(at).block(), ids::STONE);
        assert_eq!(level.block(at.offset(0, 1, 0)).block(), ids::STONE);

        assert!(placements.release("b", handle).is_err());
        placements.release("a", handle).expect("released");
        assert!(placements.take("a", WORLD, handle).is_err());
    }
}
