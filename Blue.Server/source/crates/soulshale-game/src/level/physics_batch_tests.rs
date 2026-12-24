//! Guard of the batched `BLOCK_PHYSICS` events of a multi-neighbour update
//! ([`crate::hooks::GameHooks::physics_batch`]): with a batch-taking plugin, one block change
//! fires the same events in the same order, with the same cancel effects, and leaves the same
//! world as with single events, also when a handler writes the world.

#![allow(clippy::unwrap_used, reason = "a test: a failed step fails it")]

use soulshale_data::block::property::LIT;
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, Direction};
use soulshale_block::PosExt;
use soulshale_data::block::{BlockId, BlockState, ids};

use super::neighbors::UPDATE_ORDER;
use super::tests::flat_level;
use super::update;
use crate::hooks::{Event, GameHooks, HookWorld, LentLevel, PhysicsEntry};
use crate::level::Level;

/// Physics events as seen: position, state, source block.
type Seen = Vec<(BlockPos, BlockState, BlockState)>;

/// A case: its name, the neighbour blocks by [`UPDATE_ORDER`] index, the cancelled neighbours,
/// what a handler writes.
type Case<'a> = (&'a str, &'a [(usize, BlockId)], &'a [usize], Option<Write>);

/// The handler of the first event at the first neighbour sets the second one to the block
/// ([`UPDATE_ORDER`] indices, [`OWN`] for the changed block).
type Write = (usize, usize, BlockId);

/// The changed block among the [`UPDATE_ORDER`] indices of a [`Case`].
const OWN: usize = UPDATE_ORDER.len();

/// How a plugin takes physics events.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Take {
    Single,
    /// Batches of neighbours' events.
    Batch,
    /// Batches that may end with the event of the changed block itself.
    BatchOwn,
}

/// Records every physics event (position, state, source block) and cancels those at
/// `cancel`; takes them as `take` says. The first event at `write`'s first position sets the
/// block at its second.
struct Recorder {
    take: Take,
    cancel: Vec<BlockPos>,
    write: Mutex<Option<(BlockPos, BlockPos, BlockId)>>,
    /// The blocks around [`CENTER`] the handler reads right after its write.
    read_back: Mutex<Vec<BlockState>>,
    seen: Mutex<Seen>,
    batches: Mutex<Vec<usize>>,
}

impl Recorder {
    /// The write of the event at `pos`, once.
    fn written(&self, level: &mut Level, pos: BlockPos) -> bool {
        let write = self.write.lock().unwrap().take_if(|w| w.0 == pos);
        let Some((_, to, block)) = write else {
            return false;
        };
        level.note_plugin_write();
        let written = level.set_block(to, block.default_state(), update::ALL);
        *self.read_back.lock().unwrap() = around(level);
        written
    }
}

impl GameHooks for Recorder {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::BlockPhysics
    }

    /// Only the event of a changed block itself may come without a writable level.
    fn event(&self, _world: HookWorld<'_>, event: &mut Event) {
        let (Some(state), Some(source)) = (event.state, event.key_state) else {
            panic!("a physics event without states: {event:?}");
        };
        assert_eq!(state, source, "{event:?}");
        self.seen.lock().unwrap().push((event.pos, state, source));
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        let (Some(state), Some(source)) = (event.state, event.key_state) else {
            panic!("a physics event without states: {event:?}");
        };
        self.seen.lock().unwrap().push((event.pos, state, source));
        event.cancelled = self.cancel.contains(&event.pos);
        self.written(lent.level, event.pos);
    }

    fn physics_batch(
        &self,
        level: &mut Level,
        read_only: bool,
        source: BlockState,
        entries: &mut [PhysicsEntry],
    ) -> Option<usize> {
        let own = entries.last().is_some_and(|e| e.pos == e.source);
        if self.take == Take::Single || own && self.take == Take::Batch {
            return None;
        }
        assert!(!read_only);
        self.batches.lock().unwrap().push(entries.len());
        for (i, e) in entries.iter_mut().enumerate() {
            // The world a handler reads is the one its single event would see.
            assert_eq!(level.block(e.pos), e.state, "{e:?}");
            let source = if e.pos == e.source {
                level.end_batched_updates();
                e.state
            } else {
                assert!(
                    UPDATE_ORDER.iter().any(|&d| e.source.relative(d) == e.pos),
                    "{e:?}"
                );
                source
            };
            self.seen.lock().unwrap().push((e.pos, e.state, source));
            e.cancelled = self.cancel.contains(&e.pos);
            if self.written(level, e.pos) {
                return Some(i + 1);
            }
        }
        Some(entries.len())
    }
}

const CENTER: BlockPos = BlockPos::new(8, -58, 8);

/// The position of an [`UPDATE_ORDER`] index, [`CENTER`] for [`OWN`].
fn at(i: usize) -> BlockPos {
    UPDATE_ORDER.get(i).map_or(CENTER, |&d| CENTER.relative(d))
}

/// [`CENTER`] and its neighbours.
fn around(level: &Level) -> Vec<BlockState> {
    std::iter::once(CENTER)
        .chain((0..OWN).map(at))
        .map(|p| level.block(p))
        .collect()
}

/// The events, the batch sizes and the world around [`CENTER`] after a redstone block is
/// placed there with the neighbours `layout` (by [`UPDATE_ORDER`] index) and the events at
/// the neighbours `cancel` cancelled, a handler making `write`.
fn run(
    layout: &[(usize, BlockId)],
    cancel: &[usize],
    write: Option<Write>,
    take: Take,
) -> (Seen, Vec<usize>, Vec<BlockState>) {
    let blocks: Vec<_> = layout.iter().map(|&(i, block)| (at(i), block)).collect();
    let cancel = cancel.iter().map(|&i| at(i)).collect();
    let write = write.map(|(on, to, block)| (at(on), at(to), block));
    let read: Vec<_> = std::iter::once(CENTER)
        .chain((0..UPDATE_ORDER.len()).map(at))
        .collect();
    run_at(&blocks, cancel, write, take, &read)
}

/// [`run`] with positions; the world at `read`.
fn run_at(
    blocks: &[(BlockPos, BlockId)],
    cancel: Vec<BlockPos>,
    write: Option<(BlockPos, BlockPos, BlockId)>,
    take: Take,
    read: &[BlockPos],
) -> (Seen, Vec<usize>, Vec<BlockState>) {
    let mut level = flat_level();
    for &(pos, block) in blocks {
        level.set_block(pos, block.default_state(), update::ALL);
    }
    let hooks = Arc::new(Recorder {
        take,
        cancel,
        write: Mutex::new(write),
        read_back: Mutex::new(Vec::new()),
        seen: Mutex::new(Vec::new()),
        batches: Mutex::new(Vec::new()),
    });
    level.set_hooks(hooks.clone());
    level.set_block(CENTER, ids::REDSTONE_BLOCK.default_state(), update::ALL);
    let mut world: Vec<_> = read.iter().map(|&p| level.block(p)).collect();
    world.append(&mut hooks.read_back.lock().unwrap());
    let seen = hooks.seen.lock().unwrap().clone();
    let batches = hooks.batches.lock().unwrap().clone();
    (seen, batches, world)
}

#[test]
fn batched_physics_events_match_the_single_events() {
    let (lamp, stone) = (ids::REDSTONE_LAMP, ids::STONE);
    // Neighbours: 0 west, 1 east, 2 down, 3 up, 4 north, 5 south.
    let cases: &[Case<'_>] = &[
        ("none live", &[(1, stone), (3, stone)], &[], None),
        ("live first", &[(0, lamp), (1, stone)], &[], None),
        ("live in the middle", &[(2, lamp), (4, stone)], &[], None),
        ("live last", &[(5, lamp), (0, stone)], &[], None),
        (
            "several live",
            &[(0, lamp), (3, lamp), (5, lamp)],
            &[],
            None,
        ),
        (
            "cancelled",
            &[(1, lamp), (3, lamp), (4, stone)],
            &[3, 4],
            None,
        ),
        (
            "all cancelled",
            &[(2, lamp), (5, lamp)],
            &[0, 1, 2, 3, 4, 5],
            None,
        ),
        ("write ahead", &[(3, lamp)], &[], Some((0, 3, stone))),
        ("write itself", &[(3, lamp)], &[], Some((3, 3, stone))),
        (
            "write behind",
            &[(3, lamp), (5, lamp)],
            &[],
            Some((3, 0, stone)),
        ),
        ("own cancelled", &[(1, stone)], &[OWN], None),
        ("own write", &[(1, stone)], &[], Some((OWN, 3, lamp))),
        ("own write away", &[], &[], Some((OWN, OWN, stone))),
        ("own write live", &[(1, lamp)], &[], Some((OWN, 1, stone))),
    ];
    for &(name, layout, cancel, write) in cases {
        let (single, none, world) = run(layout, cancel, write, Take::Single);
        assert!(none.is_empty(), "{name}");
        for take in [Take::Batch, Take::BatchOwn] {
            let (batched, batches, batched_world) = run(layout, cancel, write, take);
            assert!(!batches.is_empty(), "{name}: no batch");
            assert!(batches.iter().all(|&n| n >= 2), "{name}: {batches:?}");
            let with_own = batches.contains(&(UPDATE_ORDER.len() + 1));
            let live = layout.iter().any(|&(_, block)| block == lamp);
            let ends = live || write.is_some_and(|w| w.0 != OWN);
            assert!(ends || with_own == (take == Take::BatchOwn), "{name}");
            assert_eq!(batched, single, "{name}: events");
            assert_eq!(batched_world, world, "{name}: world");
        }
        for &(i, block) in layout {
            if block == lamp && write.is_none() {
                let lit = world[i + 1].flag(LIT);
                assert_eq!(lit, !cancel.contains(&i), "{name}: lamp {i}");
            }
        }
    }
}

/// The seven updates of a changed wire share batches: the same events and world as single ones,
/// also with cancelled events and a write in the middle.
#[test]
fn the_updates_of_a_wire_share_batches() {
    let (wire, stone) = (ids::REDSTONE_WIRE, ids::STONE);
    let line = |x: i32| BlockPos::new(CENTER.x + x, CENTER.y, CENTER.z);
    let mut blocks: Vec<_> = (1..=6).map(|x| (line(x).below(), stone)).collect();
    blocks.extend((1..=5).map(|x| (line(x), wire)));
    blocks.push((line(6), ids::REDSTONE_LAMP));
    let read: Vec<_> = (0..=6)
        .flat_map(|x| [line(x), line(x).below(), line(x).above()])
        .collect();
    let above = line(2).above();
    let cases = [
        ("plain", vec![], None),
        ("cancelled", vec![line(3), line(6)], None),
        ("write", vec![], Some((above, above, stone))),
        ("wire cut", vec![], Some((above, line(4), ids::AIR))),
        (
            "wire cut by its own event",
            vec![],
            Some((line(3), line(3), ids::AIR)),
        ),
    ];
    for (name, cancel, write) in cases {
        let (single, _, world) = run_at(&blocks, cancel.clone(), write, Take::Single, &read);
        for take in [Take::Batch, Take::BatchOwn] {
            let (batched, batches, batched_world) =
                run_at(&blocks, cancel.clone(), write, take, &read);
            assert!(
                batches.iter().any(|&n| n > UPDATE_ORDER.len() + 1),
                "{name}: {batches:?}"
            );
            assert_eq!(batched, single, "{name}: events");
            assert_eq!(batched_world, world, "{name}: world");
        }
    }
}

/// Breaks the lamp of the first redstone event with its drops, and notes whether physics events
/// lend the level writable.
#[derive(Default)]
struct Breaker {
    broke: Mutex<bool>,
    writable: Mutex<Vec<bool>>,
}

impl GameHooks for Breaker {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        use crate::hooks::EventKind::{BlockPhysics, BlockRedstone};
        matches!(kind, BlockPhysics | BlockRedstone)
    }

    fn event(&self, _: HookWorld<'_>, _: &mut Event) {
        self.writable.lock().unwrap().push(false);
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        if event.kind == crate::hooks::EventKind::BlockPhysics {
            self.writable.lock().unwrap().push(true);
        } else if !std::mem::replace(&mut *self.broke.lock().unwrap(), true) {
            let tool = crate::item::ItemStack::EMPTY;
            lent.level.note_plugin_write();
            let level = &mut *lent.level;
            assert!(crate::block::break_naturally(
                level, event.pos, &tool, None, true, false, false
            ));
        }
    }
}

/// A lamp a plugin breaks with its drops in the lamp's own redstone event is not placed again:
/// one lamp stays one lamp.
#[test]
fn a_block_dropped_in_its_redstone_event_is_not_placed_again() {
    let mut level = flat_level();
    level.set_game_data(Some(soulshale_gamedata::test_support::vanilla_data()));
    let lamp = CENTER.above();
    level.set_block(lamp, ids::REDSTONE_LAMP.default_state(), update::ALL);
    let hooks = Arc::new(Breaker::default());
    level.set_hooks(hooks.clone());
    level.set_block(CENTER, ids::REDSTONE_BLOCK.default_state(), update::ALL);
    assert!(*hooks.broke.lock().unwrap());
    assert!(level.block(lamp).is_air());
}

/// The comparator update of a container that changes may come while a stack is between two
/// places: its handlers get the level read-only. Other updates lend it writable.
#[test]
fn physics_events_of_a_changing_container_cannot_write() {
    let mut level = flat_level();
    level.set_block(CENTER, ids::BARREL.default_state(), update::ALL);
    let side = CENTER.relative(UPDATE_ORDER[0]);
    level.set_block(side.below(), ids::STONE.default_state(), update::ALL);
    level.set_block(side, ids::COMPARATOR.default_state(), update::ALL);
    let hooks = Arc::new(Breaker::default());
    level.set_hooks(hooks.clone());
    crate::block::container::set_changed(&mut level, CENTER);
    assert_eq!(*hooks.writable.lock().unwrap(), [false]);
    level.update_neighbors_at(CENTER, ids::STONE);
    assert!(hooks.writable.lock().unwrap()[1..].iter().all(|&w| w));
    assert_eq!(hooks.writable.lock().unwrap().len(), 1 + UPDATE_ORDER.len());
}

/// The changed block has an event of its own, before its neighbours' shapes follow: cancelled,
/// they stay. A change that may be part of a larger one lends the level read-only, a wire's
/// updates fire for every neighbour.
#[test]
fn a_changed_block_has_its_own_physics_event() {
    let fence = ids::OAK_FENCE.default_state();
    let (west, east) = (Direction::West, Direction::East);
    for cancelled in [false, true] {
        let mut level = flat_level();
        level.set_block(CENTER.relative(east), fence, update::ALL);
        let hooks = Arc::new(Recorder {
            take: Take::Single,
            cancel: if cancelled { vec![CENTER] } else { Vec::new() },
            write: Mutex::new(None),
            read_back: Mutex::new(Vec::new()),
            seen: Mutex::new(Vec::new()),
            batches: Mutex::new(Vec::new()),
        });
        level.set_hooks(hooks.clone());
        level.set_block(CENTER, fence, update::CLIENTS | update::LEND);
        let seen = hooks.seen.lock().unwrap().clone();
        assert_eq!(seen[0], (CENTER, fence, fence));
        // The neighbour connects and then this one, two changes with their own events.
        assert_eq!(seen.len(), if cancelled { 1 } else { 3 });
        let side = level.block(CENTER.relative(east));
        assert_eq!(side != fence, !cancelled);
    }
    let mut level = flat_level();
    let hooks = Arc::new(Breaker::default());
    level.set_hooks(hooks.clone());
    level.set_block(CENTER, fence, update::CLIENTS);
    assert_eq!(*hooks.writable.lock().unwrap(), [false]);
    let wire = ids::REDSTONE_WIRE.default_state();
    level.set_block(CENTER.relative(west), wire, update::NONE);
    hooks.writable.lock().unwrap().clear();
    level.update_neighbors_at(CENTER.relative(west), ids::REDSTONE_WIRE);
    assert_eq!(hooks.writable.lock().unwrap().len(), UPDATE_ORDER.len());
}
