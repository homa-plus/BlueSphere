//! Block change and fluid flow events lend their level for chunk plugin data writes
//! ([`crate::hooks::LentWrites::PluginData`]): a handler's `Chunk.getPersistentDataContainer`
//! change applies at once, as on Paper, and the block change goes on as without plugins.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_data::block::ids;

use crate::hooks::{Event, EventKind, GameHooks, LentLevel, LentWrites};
use crate::level::tests::flat_level;
use crate::level::{Level, update};

/// What the handler stores as the chunk's data.
const MARK: [u8; 3] = [1, 2, 3];

/// A plugin listening to `kind` that writes the chunk data of the event's position through
/// the lent level and records what it was lent.
struct OnEvent {
    kind: EventKind,
    lent: Mutex<Vec<LentWrites>>,
}

impl GameHooks for OnEvent {
    fn wants(&self, kind: EventKind) -> bool {
        kind == self.kind
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        if event.kind != self.kind {
            return;
        }
        self.lent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(lent.writes);
        let chunk = chunk_of(event.pos);
        lent.level
            .chunks
            .set_stored_extra(chunk, Some(Arc::from(&MARK[..])));
    }
}

/// A flat level with a plugin listening to `kind`.
fn level_with(kind: EventKind) -> (Level, Arc<OnEvent>) {
    let mut level = flat_level();
    let hooks = Arc::new(OnEvent {
        kind,
        lent: Mutex::new(Vec::new()),
    });
    level.set_hooks(hooks.clone());
    (level, hooks)
}

/// The handler was lent the chunk data only, and its write is in the chunk at `pos`.
fn assert_written(level: &Level, hooks: &OnEvent, pos: BlockPos) {
    let lent = hooks
        .lent
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(!lent.is_empty(), "the event fired");
    assert!(
        lent.iter().all(|w| *w == LentWrites::PluginData),
        "{lent:?}"
    );
    let extra = level
        .chunks
        .chunk(chunk_of(pos))
        .and_then(|c| c.extra.clone());
    assert_eq!(extra.as_deref(), Some(&MARK[..]));
}

/// `BLOCK_FLUID_FLOW` (`BlockFromToEvent`): water flowing out of a source.
#[test]
fn fluid_flow_lends_chunk_data() {
    let (mut level, hooks) = level_with(EventKind::BlockFluidFlow);
    let pos = BlockPos::new(4, -60, 4);
    let water = ids::WATER.default_state();
    level.set_block(pos, water, update::ALL);
    super::fluid::tick(&mut level, pos, water, water.fluid_state());
    assert_written(
        &level,
        &hooks,
        pos.relative(soulshale_base::Direction::North),
    );
    assert!(
        !level
            .block(pos.relative(soulshale_base::Direction::North))
            .is_air()
    );
}

/// `BLOCK_FORM` (`BlockFormEvent`): lava flowing down onto water makes stone.
#[test]
fn block_form_lends_chunk_data() {
    let (mut level, hooks) = level_with(EventKind::BlockForm);
    let (lava_pos, water_pos) = (BlockPos::new(4, -59, 4), BlockPos::new(4, -60, 4));
    let lava = ids::LAVA.default_state();
    level.set_block(water_pos, ids::WATER.default_state(), update::CLIENTS);
    level.set_block(lava_pos, lava, update::CLIENTS);
    super::fluid::tick(&mut level, lava_pos, lava, lava.fluid_state());
    assert_written(&level, &hooks, water_pos);
    assert_eq!(level.block(water_pos), ids::STONE.default_state());
}

/// `BLOCK_SPREAD` (`BlockSpreadEvent`): the change goes through the block change helper all
/// spread sites use.
#[test]
fn block_spread_lends_chunk_data() {
    let (mut level, hooks) = level_with(EventKind::BlockSpread);
    let pos = BlockPos::new(4, -60, 4);
    let fire = ids::FIRE.default_state();
    let source = pos.offset(0, 1, 0);
    assert!(super::hook_events::spread(
        &mut level,
        source,
        pos,
        fire,
        update::ALL
    ));
    assert_written(&level, &hooks, pos);
    assert_eq!(level.block(pos), fire);
}

fn chunk_of(pos: BlockPos) -> ChunkPos {
    ChunkPos::new(pos.x >> 4, pos.z >> 4)
}

/// A plugin listening to `CHUNK_LOAD` that sets a block of the loaded chunk where it was lent
/// the world (as `BlockState.update(true, false)` does) and records what it was lent.
struct OnChunkLoad(Mutex<Vec<LentWrites>>);

impl GameHooks for OnChunkLoad {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::ChunkLoad
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(lent.writes);
        if lent.writes == LentWrites::World {
            // The chunk's middle: no neighbour in another chunk to load.
            let pos = BlockPos::new(event.pos.x * 16 + 8, -60, event.pos.z * 16 + 8);
            lent.level
                .set_block(pos, ids::GOLD_BLOCK.default_state(), update::CLIENTS);
        }
    }
}

/// `ChunkLoadEvent` handlers write blocks at once, as on Paper, when a plugin loads the chunk
/// (or the chunk runtime does, outside any action); a synchronous load inside a running game
/// action lends the chunk plugin data only, as the action does not re-validate.
#[test]
fn chunk_load_lends_the_world_outside_game_actions() {
    let mut level = flat_level();
    let hooks = Arc::new(OnChunkLoad(Mutex::new(Vec::new())));
    level.set_hooks(hooks.clone());
    let lent = |hooks: &OnChunkLoad| {
        std::mem::take(
            &mut *hooks
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    };
    let gold = ids::GOLD_BLOCK.default_state();
    level.load_chunk_for_plugin(ChunkPos::new(40, 40));
    let by_plugin = lent(&hooks);
    assert!(!by_plugin.is_empty(), "the event fired");
    assert!(
        by_plugin.iter().all(|w| *w == LentWrites::World),
        "{by_plugin:?}"
    );
    assert_eq!(level.block(BlockPos::new(648, -60, 648)), gold);
    level.load_chunk(ChunkPos::new(-40, 40));
    let in_action = lent(&hooks);
    assert!(!in_action.is_empty(), "the event fired");
    assert!(
        in_action.iter().all(|w| *w == LentWrites::PluginData),
        "{in_action:?}"
    );
    assert_ne!(level.block(BlockPos::new(-632, -60, 648)), gold);
}

/// A plugin listening to `CHUNK_UNLOAD` of one chunk that reads and replaces a block of it, and
/// asks for the chunk with a ticket if `keep`; first it loads the chunk beside if `beside`.
struct OnChunkUnload {
    pos: BlockPos,
    keep: bool,
    beside: bool,
    seen: Mutex<Vec<soulshale_data::block::BlockState>>,
}

impl GameHooks for OnChunkUnload {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::ChunkUnload
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        if (event.pos.x, event.pos.z) != (self.pos.x >> 4, self.pos.z >> 4) {
            return;
        }
        assert_eq!(lent.writes, LentWrites::World);
        if self.beside {
            let beside = ChunkPos::new(event.pos.x - 1, event.pos.z);
            lent.level.load_chunk_for_plugin(beside);
            assert!(lent.level.chunks.is_accessible(beside));
        }
        let before = lent.level.loaded_block(self.pos).expect("readable");
        (self.seen.lock())
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(before);
        let gold = ids::GOLD_BLOCK.default_state();
        lent.level.set_block(self.pos, gold, update::CLIENTS);
        assert_eq!(lent.level.loaded_block(self.pos), Some(gold));
        if self.keep {
            lent.level.chunks.add_ticket(chunk_of(self.pos), 33);
        }
    }
}

/// `ChunkUnloadEvent` handlers read and write the chunk's blocks, as on Paper. The changed chunk
/// unloads once its light is right, without a second event; one a handler asked for stays.
#[test]
fn chunk_unload_lends_the_chunk_once() {
    let pos = BlockPos::new(20 * 16 + 8, -60, 8);
    let chunk = chunk_of(pos);
    for (keep, beside) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut level = flat_level();
        let ticket = level.chunks.add_ticket(chunk, 33);
        for _ in 0..4 {
            level.tick_chunk_runtime();
        }
        let stone = ids::STONE.default_state();
        level.set_block(pos, stone, update::CLIENTS);
        let hooks = Arc::new(OnChunkUnload {
            pos,
            keep,
            beside,
            seen: Mutex::new(Vec::new()),
        });
        level.set_hooks(hooks.clone());
        level.chunks.remove_ticket(ticket);
        for _ in 0..3 {
            level.chunks.purge_stale_tickets();
            level.tick_chunk_runtime();
        }
        assert_eq!(level.loaded_block(pos), None, "hidden before it unloads");
        assert!(level.chunks.request_unload(chunk, true));
        for _ in 0..2 {
            for _ in 0..8 {
                level.chunks.end_tick();
                level.chunks.purge_stale_tickets();
                level.tick_chunk_runtime();
            }
            // The chunk loaded beside it held it for a moment: its unload waits anew.
            level.chunks.request_unload(chunk, true);
        }
        let seen = (hooks.seen.lock()).unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(*seen, [stone], "told once with the block as it was");
        assert_eq!(level.chunks.is_loaded_full(chunk), keep);
        let gold = keep.then(|| ids::GOLD_BLOCK.default_state());
        assert_eq!(level.loaded_block(pos), gold);
    }
}
