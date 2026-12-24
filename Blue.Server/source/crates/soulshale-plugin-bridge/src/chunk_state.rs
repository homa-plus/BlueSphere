//! Chunk states, captures, force-loaded chunks (`/forceload`) and plugin chunk tickets.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use super::ReadWorld;
use std::sync::{Arc, OnceLock};

use soulshale_abi::{chunks::chunk_state, status};
use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_chunk::{ChunkStatus, ProtoChunk};
use soulshale_game::level::{FORCED_TICKET_LEVEL, Level};
use soulshale_plugin_host::api::chunks::{ChunkCaptured, ChunkRead};
use soulshale_world::chunks::{
    BLOCK_TICKING_LEVEL, ChunkCapture, Chunks, ENTITY_TICKING_LEVEL, TicketId, Visibility,
};

use super::{PluginWorld, chunk_batch};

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
pub(super) fn chunk_capture(w: &impl ReadWorld, x: i32, z: i32) -> Result<Arc<dyn ChunkCaptured>> {
    Ok(Arc::new(Captured::of(w.level()?, ChunkPos::new(x, z))))
}

/// A captured chunk and its world's names and ids (for Vanilla's chunk NBT).
struct Captured {
    capture: ChunkCapture,
    /// The record of a [`ChunkCapture::Stored`] once it was read, so every read of the capture
    /// sees the same chunk; `None` in it for one that was never generated.
    record: OnceLock<Option<Arc<ProtoChunk>>>,
    info: soulshale_chunk::slots::WorldInfo,
}

impl Captured {
    fn of(level: &Level, pos: ChunkPos) -> Self {
        Captured {
            capture: level.capture_for_reader(pos),
            record: OnceLock::new(),
            info: level.chunks.info().clone(),
        }
    }

    /// The record of a stored chunk, read from `store` at the first call; a failed read is
    /// tried again at the next one.
    fn record(
        &self,
        store: &dyn soulshale_chunk::slots::ChunkStore,
        codec: &dyn soulshale_chunk::slots::ChunkCodec,
        dimension: soulshale_chunk::slots::DimensionId,
        pos: ChunkPos,
    ) -> Result<Option<&Arc<ProtoChunk>>> {
        if let Some(record) = self.record.get() {
            return Ok(record.as_ref());
        }
        let record = match soulshale_storage::blocking::load(store, codec, dimension, &[pos]).pop()
        {
            Some(Ok(record)) => record.map(Arc::new),
            None => return Err(status::ERROR),
            Some(Err(e)) => {
                log::warn!("A plugin's chunk read of {}, {} failed: {e}", pos.x, pos.z);
                return Err(status::ERROR);
            }
        };
        // Two threads may read it at once; the first one's record counts for both.
        Ok(self.record.get_or_init(|| record).as_ref())
    }
}

impl ChunkCaptured for Captured {
    fn read(&self, read: &mut ChunkRead<'_>, may_wait: bool) -> Result<()> {
        let (chunk, block_entities) = match &self.capture {
            ChunkCapture::Live(live) => {
                // The first call saves them all: only when they are wanted.
                let list = if read.block_entities.is_some() {
                    live.block_entities()
                } else {
                    &[]
                };
                (live.chunk(), list)
            }
            ChunkCapture::Stored {
                store,
                codec,
                dimension,
                pos,
            } => {
                if !may_wait && self.record.get().is_none() {
                    return Err(status::WRONG_OWNER);
                }
                let chunk = self
                    .record(&**store, &**codec, *dimension, *pos)?
                    .filter(|chunk| chunk.status == ChunkStatus::Full)
                    .ok_or(status::NOT_FOUND)?;
                (&**chunk, &chunk.block_entities[..])
            }
        };
        (read.x, read.z) = (chunk.pos.x, chunk.pos.z);
        chunk_batch::read_blocks(&chunk.chunk, &mut read.sections)?;
        if let Some(out) = &mut read.block_entities {
            let mut list: Vec<_> = block_entities.iter().collect();
            list.sort_unstable_by_key(|d| (d.pos.y, d.pos.z, d.pos.x));
            out.extend(
                list.into_iter()
                    .filter_map(soulshale_game::level::stored_block_entity),
            );
        }
        Ok(())
    }

    fn nbt(&self) -> Result<Option<Vec<u8>>> {
        let chunk = match &self.capture {
            ChunkCapture::Live(live) => live.to_chunk(),
            ChunkCapture::Stored {
                store,
                codec,
                dimension,
                pos,
            } => match self.record(&**store, &**codec, *dimension, *pos)? {
                Some(chunk) => Arc::clone(chunk),
                None => return Ok(None),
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
pub(super) fn chunk_ticket(
    w: &mut PluginWorld<'_>,
    plugin: &str,
    x: i32,
    z: i32,
    add: bool,
) -> Result<()> {
    w.0.ports()?;
    // Before the look at the build: when it stops after that, the ticket has the time of before
    // and goes with the others.
    let disabled = &w.1.plugin().plugins_disabled;
    let at = add.then(|| disabled.load(std::sync::atomic::Ordering::Acquire));
    if soulshale_plugin_host::api::calling_build_stopped() {
        return Ok(());
    }
    if add {
        w.1.plugin()
            .plugin_chunk_work
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let mut tickets = std::mem::take(w.0.ports_mut()?.plugin_tickets());
    tickets.set(&mut w.0.level_mut().chunks, plugin, ChunkPos::new(x, z), at);
    *w.0.ports_mut()?.plugin_tickets() = tickets;
    Ok(())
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
    use soulshale_data::block::{BlockId, BlockState, ids};
    use soulshale_game::item::ItemStack;
    use soulshale_game::level::BlockEntity;
    use soulshale_game::level::update;
    use soulshale_nbt::Tag;
    use soulshale_plugin_host::api::chunks::SectionRead;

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
        let nbt = captured.nbt().unwrap().expect("captured");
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

    /// A section as a read gives it.
    #[derive(Debug, PartialEq)]
    struct Section {
        states: Vec<u32>,
        biomes: Vec<u32>,
        block_entities: Vec<soulshale_nbt::Compound>,
        pos: (i32, i32),
    }

    /// Reads the section `y` with `read`.
    fn section(y: i32, read: impl FnOnce(&mut ChunkRead<'_>) -> Result<()>) -> Result<Section> {
        let (mut palette, mut indices) = (vec![0; 4096], vec![0; 4096]);
        let mut biomes = vec![0; 4096];
        let mut batch = ChunkRead {
            x: 0,
            z: 0,
            load: false,
            sections: vec![SectionRead {
                y,
                palette: &mut palette,
                palette_len: 0,
                indices: &mut indices,
                biomes: Some(&mut biomes),
            }],
            block_entities: Some(Vec::new()),
        };
        read(&mut batch)?;
        let pos = (batch.x, batch.z);
        let block_entities = batch.block_entities.take().unwrap_or_default();
        Ok(Section {
            states: indices.iter().map(|&i| palette[usize::from(i)]).collect(),
            biomes,
            block_entities,
            pos,
        })
    }

    /// Every read of a capture gives what `chunks.read` gave at its moment, whatever changes
    /// in the world since, also on several threads and in a callback; `nbt` still completes it.
    #[test]
    fn a_capture_is_read_again_and_again() {
        let mut level = crate::test_level::flat_level();
        let origin = ChunkPos::new(0, 0);
        let [chest, later] = [1, 3].map(|x| BlockPos::new(x, -60, 1));
        assert!(level.set_block(chest, ids::CHEST.default_state(), update::ALL));
        put(&mut level, chest, 7);
        level.chunks.modify_chunk(origin, |proto| {
            proto.chunk.biomes_mut(0).set_at(1, 2, 3, 5);
        });
        let live = |level: &Level| {
            section(-4, |read| chunk_batch::read_sections(level, origin, read)).expect("loaded")
        };
        let before = live(&level);
        assert_eq!(before.block_entities.len(), 1);
        let captured = Captured::of(&level, origin);

        put(&mut level, chest, 1);
        assert!(level.set_block(later, ids::CHEST.default_state(), update::ALL));
        assert!(level.set_block(BlockPos::new(0, -61, 0), BlockState::AIR, update::ALL));
        level.chunks.modify_chunk(origin, |proto| {
            proto.chunk.biomes_mut(0).set_at(1, 2, 3, 6);
        });
        let after = live(&level);
        assert!(after.states != before.states && after.biomes != before.biomes);

        std::thread::scope(|threads| {
            for _ in 0..4 {
                threads.spawn(|| {
                    for _ in 0..3 {
                        let read = section(-4, |read| captured.read(read, false));
                        assert_eq!(read.as_ref(), Ok(&before));
                    }
                });
            }
        });
        assert_eq!(
            section(100, |read| captured.read(read, true)),
            Err(status::INVALID_ARGUMENT)
        );
        assert!(captured.nbt().is_ok_and(|nbt| nbt.is_some()));
        assert_eq!(section(-4, |read| captured.read(read, false)), Ok(before));
    }

    /// A chunk that is not in memory is read from storage once, off the owners; from then on
    /// every thread reads it, and a later save does not change it.
    #[test]
    fn a_stored_chunk_is_read_from_storage_once() {
        use soulshale_chunk::slots::{
            ChunkStore, CompletionTarget, DimensionId, MemoryStore, Priority, RecordKey, StoreOp,
            Token,
        };
        let store = Arc::new(MemoryStore::default());
        let chunks = crate::test_level::flat_chunks_in(
            Arc::new(soulshale_world::chunks::InlineExecutor),
            store.clone(),
        );
        let info = chunks.info().clone();
        let codec: Arc<dyn soulshale_chunk::slots::ChunkCodec> = Arc::new(
            soulshale_storage::AnvilCodec::new(&info, soulshale_storage::Compression::None),
        );
        let save = |x: i32, status: ChunkStatus, block: BlockState| {
            let pos = ChunkPos::new(x, 2);
            let mut chunk = ProtoChunk::empty(pos, &info);
            chunk.status = status;
            chunk.chunk.set_block(0, -64, 0, block.0);
            let (meta, bytes) = codec.encode(&chunk).expect("encoded");
            let key = RecordKey::chunk(DimensionId(0), pos);
            let (to, _) = CompletionTarget::channel();
            let put = vec![StoreOp::Put { key, meta, bytes }];
            store.submit(Token(0), put, Priority::View(0), to);
        };
        let captured = |x: i32| Captured {
            capture: chunks.capture_for_reader(ChunkPos::new(x, 2)),
            record: OnceLock::new(),
            info: info.clone(),
        };
        let first = |captured: &Captured, may_wait: bool| {
            section(-4, |read| captured.read(read, may_wait)).map(|s| (s.states[0], s.pos))
        };
        let [stone, dirt] = [ids::STONE, ids::DIRT].map(BlockId::default_state);
        save(1, ChunkStatus::Full, stone);
        save(2, ChunkStatus::Terrain, stone);

        let full = captured(1);
        assert_eq!(first(&full, false), Err(status::WRONG_OWNER));
        let read = Ok((u32::from(stone.0), (1, 2)));
        assert_eq!(first(&full, true), read);
        save(1, ChunkStatus::Full, dirt);
        assert_eq!(first(&full, true), read);
        assert_eq!(first(&full, false), read, "it is in memory now");

        assert_eq!(first(&captured(2), true), Err(status::NOT_FOUND), "started");
        assert_eq!(first(&captured(3), true), Err(status::NOT_FOUND), "never");
    }
}
