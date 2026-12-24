//! What a trim call needs from the world thread: the world's store and facts, a guard that asks
//! the world thread which chunks are free, and the unloading of chosen chunks.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use soulshale_base::ChunkPos;
use soulshale_storage::trim::run::{Change, Owned};
use soulshale_storage::trim::{Guard, Keep, Target};
use soulshale_world::chunks::ChunkCapture;

use crate::frame::Frame;
use crate::global::Global;
use crate::world::{ServerWorld, WorldId};

/// What the world thread tells a trim besides its store.
pub(super) struct Facts {
    /// The world's view distance in chunks.
    pub(super) view_distance: i32,
    /// The chunks of the players in it now.
    pub(super) players: Vec<ChunkPos>,
}

/// Chunks of a player in `w`.
fn player_chunks(w: &ServerWorld) -> Vec<ChunkPos> {
    let entities = &w.level().entities;
    entities
        .all_players()
        .filter_map(|(id, _)| {
            let pos = entities.store.get(id)?.pos();
            Some(ChunkPos::new(
                soulshale_base::math::floor(pos.x) >> 4,
                soulshale_base::math::floor(pos.z) >> 4,
            ))
        })
        .collect()
}

/// The world's store, codec and facts, from the world thread; `None` if the world is gone.
pub(super) fn target(frame: &Frame, world: WorldId) -> Option<(Target, Facts)> {
    let watch = frame.operator.trim.watch(world)?;
    let name = frame
        .global
        .world
        .dimensions
        .name_or_overworld(world)
        .to_owned();
    let (tx, rx) = mpsc::channel();
    let queued = frame.run_in_world(world, move |w| {
        // A chunk far outside the world is never in memory: its capture names the store.
        let far = ChunkPos::new(i32::MAX / 2, i32::MAX / 2);
        if let ChunkCapture::Stored {
            store,
            codec,
            dimension,
            ..
        } = w.chunks().capture_for_reader(far)
        {
            let facts = Facts {
                view_distance: w.chunks().settings().view_distance,
                players: player_chunks(w),
            };
            let target = Target {
                store,
                watch,
                codec,
                dimension,
                name,
                dir: w.data.dir().to_owned(),
            };
            let _ = tx.send((target, facts));
        }
    });
    if !queued {
        return None;
    }
    rx.recv_timeout(Duration::from_secs(60)).ok()
}

/// Whether a player of `players` is within `margin` chunks of `pos`.
fn player_near(players: &[ChunkPos], margin: i32, pos: ChunkPos) -> bool {
    players
        .iter()
        .any(|p| (p.x - pos.x).abs() <= margin && (p.z - pos.z).abs() <= margin)
}

/// The view distance and two chunks: how far around a player no chunk changes.
fn player_margin(w: &ServerWorld) -> i32 {
    w.chunks().settings().view_distance + 2
}

/// Chosen chunks waiting to be unloaded at a time: they are written back on the world's tick.
const UNLOAD_AT_ONCE: usize = 64;

/// How long no chosen chunk may finish unloading before the rest counts as loaded: saving is
/// switched off, light is still computed around them, or the world does not tick.
const UNLOAD_WAIT: Duration = Duration::from_secs(10);

/// Unloads `chunks`, a few at a time, and waits until the store has their last state: for each
/// chunk why it stays, `None` when it is only stored now. `None` if the owner is gone.
pub(super) fn unload(
    frame: &Frame,
    world: WorldId,
    chunks: &[ChunkPos],
) -> Option<Vec<Option<Keep>>> {
    let mut out = vec![Some(Keep::Loaded); chunks.len()];
    let mut waiting: Vec<(usize, ChunkPos)> = chunks.iter().copied().enumerate().collect();
    let mut since = soulshale_platform::time::now();
    while !waiting.is_empty() {
        let before = waiting.len();
        let (tx, rx) = mpsc::channel();
        let asked = waiting;
        let queued = frame.run_in_world(world, move |w| {
            let _ = tx.send(unload_step(w, asked));
        });
        if !queued {
            return None;
        }
        let (done, left) = answer(&rx, frame)?;
        for (index, keep) in done {
            out[index] = keep;
        }
        waiting = left;
        if waiting.len() < before {
            since = soulshale_platform::time::now();
        } else if since.elapsed() > UNLOAD_WAIT {
            break;
        }
        if !waiting.is_empty() {
            soulshale_platform::thread::sleep(Duration::from_millis(50));
        }
    }
    Some(out)
}

/// The chunks a step of [`unload`] is done with, and those still to unload.
type Unloading = (Vec<(usize, Option<Keep>)>, Vec<(usize, ChunkPos)>);

/// One look of [`unload`] on the world's owner.
fn unload_step(w: &mut ServerWorld, chunks: Vec<(usize, ChunkPos)>) -> Unloading {
    let margin = player_margin(w);
    let players = player_chunks(w);
    let (mut done, mut left) = (Vec::new(), Vec::new());
    for (index, pos) in chunks {
        if left.len() >= UNLOAD_AT_ONCE {
            left.push((index, pos));
        } else if player_near(&players, margin, pos) {
            done.push((index, Some(Keep::Player)));
        } else if w.chunks().is_only_stored(pos) {
            done.push((index, None));
        } else if w.level_mut().chunks.request_unload(pos, true) {
            left.push((index, pos));
        } else {
            done.push((index, Some(Keep::Loaded)));
        }
    }
    (done, left)
}

/// Waits for what a task on the world's owner answers; `None` if it never will or the server
/// stops: the world may not run tasks any more then.
fn answer<T>(rx: &mpsc::Receiver<T>, frame: &Frame) -> Option<T> {
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(answer) => return Some(answer),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) if frame.operator.trim.stopping() => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Asks the world thread which chunks may change: not in memory, not being saved, no player
/// within the view distance and two chunks.
pub(super) struct Online {
    pub(super) frame: Arc<Frame>,
    pub(super) world: WorldId,
}

/// Whether the last ticks left room: their average below 70 % of the tick time.
pub(super) fn ticks_have_room(global: &Global) -> bool {
    let budget_ms = 1000.0 / f64::from(global.ticking.tick_rate().tick_rate()).max(0.1);
    global
        .ticking
        .tick_times
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .window(20)
        .is_none_or(|w| w.mean < budget_ms * 0.7)
}

impl Guard for Online {
    fn on_owner(&self, candidates: Vec<ChunkPos>, change: Change) -> Option<Owned> {
        let (tx, rx) = mpsc::channel();
        let handle = self.frame.handle.get()?.clone();
        let journaled = self.frame.global.world.level.writer().journal().is_some();
        let queued = self.frame.run_in_world(self.world, move |w| {
            let margin = player_margin(w);
            let players = player_chunks(w);
            let mut free = Vec::with_capacity(candidates.len());
            let mut held = Vec::new();
            for pos in candidates {
                if player_near(&players, margin, pos) {
                    held.push((pos, Keep::Player));
                } else if w.chunks().is_only_stored(pos) {
                    free.push(pos);
                } else {
                    held.push((pos, Keep::Loaded));
                }
            }
            let owned = Owned {
                changed: change(free),
                held,
            };
            if journaled && !owned.changed.is_empty() {
                // Compact or retire undo records only after the on-disk targets
                // have caught up. Only the background trim caller waits.
                handle.run_global(move |server| {
                    server.publish_worlds(Some(Box::new(move |saved| {
                        if saved.is_ok() {
                            let _ = tx.send(owned);
                        }
                    })));
                });
            } else {
                let _ = tx.send(owned);
            }
        });
        if !queued {
            return None;
        }
        // What a task removes after a stop is in the undo store already.
        answer(&rx, &self.frame)
    }
}

/// Bytes free on the disk of `path`; `None` where the system does not tell.
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    soulshale_platform::fs::free_space(path)
}
