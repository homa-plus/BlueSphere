//! Chunk states, captures, force-loaded chunks (`/forceload`) and plugin chunk tickets.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use super::ReadWorld;
use soulshale_abi::{chunks::chunk_state, status};
use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_game::level::{FORCED_TICKET_LEVEL, Level};
use soulshale_world::chunks::{
    BLOCK_TICKING_LEVEL, Chunks, ENTITY_TICKING_LEVEL, TicketId, Visibility,
};

use super::PluginWorld;

type Result<T> = std::result::Result<T, i32>;

pub(super) fn chunk_state(w: &impl ReadWorld, x: i32, z: i32) -> Result<u32> {
    let chunks = &w.level()?.chunks;
    let pos = ChunkPos::new(x, z);
    if chunks.visibility(pos) == Visibility::Hidden {
        return Ok(chunk_state::UNLOADED);
    }
    let level = chunks.level(pos);
    Ok(if level <= ENTITY_TICKING_LEVEL {
        chunk_state::ENTITY_TICKING
    } else if level == BLOCK_TICKING_LEVEL {
        chunk_state::BLOCK_TICKING
    } else {
        chunk_state::FULL
    })
}

/// A chunk captured for a plugin's reader on another thread (`chunk_capture`).
pub(super) fn chunk_capture(
    w: &impl ReadWorld,
    x: i32,
    z: i32,
) -> Result<Box<dyn soulshale_plugin_host::api::chunks::ChunkCaptured>> {
    Ok(Box::new(Captured::of(w.level()?, ChunkPos::new(x, z))))
}

/// A captured chunk and its world's names and ids (for Vanilla's chunk NBT).
struct Captured {
    capture: soulshale_world::chunks::ChunkCapture,
    info: soulshale_chunk::slots::WorldInfo,
}

impl Captured {
    fn of(level: &Level, pos: ChunkPos) -> Self {
        Captured {
            capture: level.capture_for_reader(pos),
            info: level.chunks.info().clone(),
        }
    }
}

impl soulshale_plugin_host::api::chunks::ChunkCaptured for Captured {
    fn nbt(self: Box<Self>) -> Result<Option<Vec<u8>>> {
        use soulshale_world::chunks::ChunkCapture;
        let chunk = match self.capture {
            ChunkCapture::Live(live) => live.into_chunk(),
            ChunkCapture::Stored {
                store,
                codec,
                dimension,
                pos,
            } => match soulshale_storage::blocking::load(&*store, &*codec, dimension, &[pos]).pop()
            {
                Some(Ok(Some(chunk))) => std::sync::Arc::new(chunk),
                Some(Ok(None)) => return Ok(None),
                None => return Err(status::ERROR),
                Some(Err(e)) => {
                    log::warn!("A plugin's chunk read of {}, {} failed: {e}", pos.x, pos.z);
                    return Err(status::ERROR);
                }
            },
        };
        let root = soulshale_storage::Codec::new(&self.info)
            .write(&chunk)
            .map_err(|_| status::ERROR)?;
        let mut out = Vec::new();
        soulshale_nbt::write::write_named("", &root, &mut out).map_err(|_| status::ERROR)?;
        Ok(Some(out))
    }
}

/// `ServerLevel.setChunkForced` as `/forceload add` and `remove` of one chunk (saved with the
/// world's chunk tickets).
pub(super) fn force_load(w: &mut PluginWorld<'_>, x: i32, z: i32, on: bool) {
    w.0.level_mut().set_chunk_forced(ChunkPos::new(x, z), on);
}

/// A plugin that holds a ticket on a chunk, and how many plugins had been disabled when it took
/// it ([`crate::PluginParts::plugins_disabled`]).
type Holder = (Box<str>, u64);

/// The chunk tickets plugins hold in a world: while at least one plugin holds one on a chunk,
/// a load and a simulation ticket keep it loaded and entity ticking like a forced chunk. Each
/// plugin holds at most one per chunk; they are not saved.
#[derive(Debug, Default)]
pub struct PluginTickets {
    chunks: FxHashMap<ChunkPos, (Vec<Holder>, TicketId, TicketId)>,
    /// The plugins' asynchronous chunk requests.
    pub requests: super::chunk_requests::ChunkRequests,
}

impl PluginTickets {
    /// Adds (`Some`: the time of the [`Holder`]) or removes `plugin`'s ticket on a chunk.
    fn set(&mut self, chunks: &mut Chunks, plugin: &str, pos: ChunkPos, add: Option<u64>) {
        use std::collections::hash_map::Entry;
        match self.chunks.entry(pos) {
            Entry::Occupied(mut entry) => {
                let holders = &mut entry.get_mut().0;
                let held = holders.iter().position(|(p, _)| &**p == plugin);
                match (add, held) {
                    (Some(at), None) => holders.push((plugin.into(), at)),
                    (Some(at), Some(i)) => {
                        if let Some(holder) = holders.get_mut(i) {
                            holder.1 = at;
                        }
                    }
                    (None, Some(i)) => {
                        holders.swap_remove(i);
                        if holders.is_empty() {
                            let (_, load, simulation) = entry.remove();
                            chunks.remove_ticket(load);
                            chunks.remove_simulation_ticket(simulation);
                        }
                    }
                    (None, None) => {}
                }
            }
            Entry::Vacant(slot) => {
                let Some(at) = add else { return };
                let load = chunks.add_ticket(pos, FORCED_TICKET_LEVEL);
                let simulation = chunks.add_simulation_ticket(pos, FORCED_TICKET_LEVEL);
                slot.insert((vec![(plugin.into(), at)], load, simulation));
            }
        }
    }

    /// Drops every ticket `plugin` took before it was the `disabled`th plugin that was
    /// disabled.
    pub fn drop_plugin(&mut self, chunks: &mut Chunks, plugin: &str, disabled: u64) {
        let held: Vec<ChunkPos> = self
            .chunks
            .iter()
            .filter(|(_, (holders, ..))| {
                holders
                    .iter()
                    .any(|(p, at)| &**p == plugin && *at < disabled)
            })
            .map(|(pos, _)| *pos)
            .collect();
        for pos in held {
            self.set(chunks, plugin, pos, None);
        }
        self.requests.drop_plugin(chunks, plugin);
    }
}

/// Adds or removes a plugin's ticket on a chunk. A queued call of a build that stopped since
/// changes nothing: its tickets are gone, those held now are its next build's.
pub(super) fn chunk_ticket(w: &mut PluginWorld<'_>, plugin: &str, x: i32, z: i32, add: bool) {
    // Before the look at the build: when it stops after that, the ticket has the time of before
    // and goes with the others.
    let disabled = &w.1.plugin().plugins_disabled;
    let at = add.then(|| disabled.load(std::sync::atomic::Ordering::Acquire));
    if soulshale_plugin_host::api::calling_build_stopped() {
        return;
    }
    if add {
        w.1.plugin()
            .plugin_chunk_work
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let mut tickets = std::mem::take(w.0.plugin_tickets());
    tickets.set(&mut w.0.level_mut().chunks, plugin, ChunkPos::new(x, z), at);
    *w.0.plugin_tickets() = tickets;
}

/// Drops a disabled plugin's chunk tickets in every world, each on its own thread.
pub(super) fn plugin_disabled(
    global: &dyn crate::PluginFrame,
    frame: &std::sync::Arc<dyn crate::PluginFrame>,
    plugin: &str,
) {
    let disabled = &global.plugin().plugins_disabled;
    let disabled = disabled.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    for id in global.parts().world.dimensions.worlds() {
        let plugin = plugin.to_owned();
        frame.run_in_world(id, move |w| {
            let mut tickets = std::mem::take(w.plugin_tickets());
            tickets.drop_plugin(&mut w.level_mut().chunks, &plugin, disabled);
            *w.plugin_tickets() = tickets;
        });
    }
}

// --- World border -------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_base::BlockPos;
    use soulshale_data::block::{BlockState, ids};
    use soulshale_game::item::ItemStack;
    use soulshale_game::level::BlockEntity;
    use soulshale_game::level::update;
    use soulshale_nbt::Tag;
    use soulshale_plugin_host::api::chunks::ChunkCaptured;

    /// A world drops a disabled plugin's tickets a moment later: what its next build took by
    /// then stays, also on a chunk the old one had.
    #[test]
    fn a_new_builds_tickets_outlive_the_drop_of_the_old_ones() {
        let mut level = crate::test_level::flat_level();
        let mut tickets = PluginTickets::default();
        let [old, both, other] = [1, 2, 3].map(|x| ChunkPos::new(x, 0));
        for (plugin, pos, at) in [
            ("shop", old, 0),
            ("shop", both, 0),
            ("bank", old, 0),
            ("bank", other, 0),
            ("shop", both, 1),
        ] {
            tickets.set(&mut level.chunks, plugin, pos, Some(at));
        }
        tickets.drop_plugin(&mut level.chunks, "shop", 1);
        let mut left: Vec<(i32, String)> = tickets
            .chunks
            .iter()
            .flat_map(|(pos, (holders, ..))| holders.iter().map(|(p, _)| (pos.x, p.to_string())))
            .collect();
        left.sort();
        let is = |x, plugin: &str| (x, plugin.to_owned());
        assert_eq!(left, [is(1, "bank"), is(2, "shop"), is(3, "bank")]);
    }

    /// The chests of a capture: position and the items' counts.
    fn chests(level: &Level) -> Vec<(BlockPos, Vec<i32>)> {
        let captured = Captured::of(level, ChunkPos::new(0, 0));
        let nbt = Box::new(captured).nbt().unwrap().expect("captured");
        let root = {
            let mut budget = soulshale_nbt::Budget::record(nbt.len());
            soulshale_nbt::read::read_named(&mut &nbt[..], &mut budget).unwrap()
        };
        let Some(Tag::List(list)) = root.get("block_entities") else {
            return Vec::new();
        };
        let int = |tag: Option<&Tag>| match tag {
            Some(Tag::Int(v)) => *v,
            other => panic!("{other:?}"),
        };
        let mut chests: Vec<(BlockPos, Vec<i32>)> = list
            .0
            .iter()
            .map(|tag| {
                let Tag::Compound(nbt) = tag else {
                    panic!("{tag:?}")
                };
                let pos = BlockPos::new(int(nbt.get("x")), int(nbt.get("y")), int(nbt.get("z")));
                let counts = match nbt.get("Items") {
                    Some(Tag::List(items)) => items
                        .0
                        .iter()
                        .map(|item| match item {
                            Tag::Compound(item) => int(item.get("count")),
                            other => panic!("{other:?}"),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                (pos, counts)
            })
            .collect();
        chests.sort_unstable_by_key(|(p, _)| p.x);
        chests
    }

    fn put(level: &mut Level, pos: BlockPos, count: i32) {
        match level.block_entity_mut(pos) {
            Some(BlockEntity::Container(c)) => {
                c.items[0] = ItemStack::new(soulshale_data::item::ids::DIAMOND.0, count);
            }
            other => panic!("{other:?}"),
        }
    }

    /// A capture holds the chests as they are now, not as of the last save, and leaves the
    /// chunk's save state alone.
    #[test]
    fn a_capture_holds_the_live_block_entities() {
        let mut level = crate::test_level::flat_level();
        let [changed, removed, placed] = [1, 3, 5].map(|x| BlockPos::new(x, -60, 1));
        let chest = ids::CHEST.default_state();
        for pos in [changed, removed] {
            assert!(level.set_block(pos, chest, update::ALL));
            put(&mut level, pos, 1);
        }
        level.save(true);
        assert_eq!(
            chests(&level),
            [(changed, vec![1]), (removed, vec![1])],
            "saved"
        );

        put(&mut level, changed, 7);
        assert_eq!(level.chunks.save_state().0, 0);
        assert_eq!(chests(&level), [(changed, vec![7]), (removed, vec![1])]);
        assert_eq!(level.chunks.save_state().0, 0, "a capture changes nothing");

        assert!(level.set_block(removed, BlockState::AIR, update::ALL));
        assert!(level.set_block(placed, chest, update::ALL));
        put(&mut level, placed, 9);
        assert_eq!(chests(&level), [(changed, vec![7]), (placed, vec![9])]);
    }
}
