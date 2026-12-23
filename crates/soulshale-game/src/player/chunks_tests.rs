//! The players' chunk sending with the world's readiness changes
//! ([`PlayerChunks::note_ready`]) against checking every pending chunk each time.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_protocol::SharedPacket;
use soulshale_world::chunks::ReadyChanges;

use super::{ChunkSource, PlayerChunks};
use crate::player::sink::PacketSink;

/// Chunks that are ready by a set the test changes.
#[derive(Default)]
struct Source(RefCell<FxHashSet<ChunkPos>>);

impl ChunkSource for Source {
    fn chunk_packet(&self, pos: ChunkPos) -> Option<Arc<SharedPacket>> {
        self.0
            .borrow()
            .contains(&pos)
            .then(|| Arc::new(SharedPacket::new(pos.as_long().to_le_bytes().to_vec())))
    }
}

#[derive(Default)]
struct Sink(Mutex<Vec<Vec<u8>>>);

impl PacketSink for Sink {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

/// A small deterministic generator (64-bit LCG).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, bound: u32) -> i32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        i32::try_from((self.0 >> 33).checked_rem(u64::from(bound)).unwrap_or(0)).unwrap_or(0)
    }
}

/// What the client holds after the reported sends and forgets; fails on a chunk sent while
/// the client has it, sent while not ready or outside the view, or forgotten while it lacks it.
fn follow(
    player: &mut PlayerChunks,
    held: &mut FxHashSet<ChunkPos>,
    ready: &FxHashSet<ChunkPos>,
    tick: i32,
) {
    for (pos, sent) in player.take_reported() {
        if sent {
            assert!(held.insert(pos), "{pos:?} sent twice (tick {tick})");
            assert!(
                ready.contains(&pos),
                "{pos:?} sent while not ready (tick {tick})"
            );
            assert!(
                player.view().is_some_and(|v| v.contains(pos, true)),
                "{pos:?} sent outside the view (tick {tick})"
            );
        } else {
            assert!(
                held.remove(&pos),
                "{pos:?} forgotten but not held (tick {tick})"
            );
        }
    }
}

/// Chunks become ready and stop being ready (they unload) at random while the view moves,
/// jumps and the client answers batches; between ticks chunks go out too. A player told only
/// which chunks became ready sends the same bytes in every tick as one that checks every
/// pending chunk (the polling before), never sends a chunk twice, outside its view or when it
/// is not ready, and in the end has every chunk of its view.
#[test]
fn readiness_changes_send_what_checking_everything_sends() {
    for seed in 0..8_u64 {
        let mut rng = Lcg(seed);
        let source = Source::default();
        let (fed_sink, polled_sink) = (Sink::default(), Sink::default());
        let mut fed = PlayerChunks::new(false);
        let mut polled = PlayerChunks::new(false);
        let (mut fed_held, mut polled_held) = (FxHashSet::default(), FxHashSet::default());
        let mut center = ChunkPos::new(0, 0);
        let mut since: FxHashMap<ChunkPos, bool> = FxHashMap::default();
        for tick in 0..600 {
            let settle = tick >= 500;
            if !settle && rng.next(10) == 0 {
                center = if rng.next(8) == 0 {
                    ChunkPos::new(rng.next(40) - 20, rng.next(40) - 20)
                } else {
                    ChunkPos::new(center.x + rng.next(3) - 1, center.z + rng.next(3) - 1)
                };
            }
            fed.update_view(center, 4, &fed_sink);
            polled.update_view(center, 4, &polled_sink);
            // Readiness changes: chunks around the view become ready, some unload again.
            {
                let mut ready = source.0.borrow_mut();
                for _ in 0..rng.next(30) {
                    let pos =
                        ChunkPos::new(center.x + rng.next(13) - 6, center.z + rng.next(13) - 6);
                    let unload = !settle && rng.next(5) == 0;
                    let changed = if unload {
                        ready.remove(&pos)
                    } else {
                        ready.insert(pos)
                    };
                    if changed {
                        since.insert(pos, !unload);
                    }
                }
                if settle {
                    for x in -6..=6 {
                        for z in -6..=6 {
                            let pos = ChunkPos::new(center.x + x, center.z + z);
                            if ready.insert(pos) {
                                since.insert(pos, true);
                            }
                        }
                    }
                }
            }
            let changes = ReadyChanges::listed(
                std::mem::take(&mut since)
                    .into_iter()
                    .filter_map(|(pos, ready)| ready.then_some(pos))
                    .collect(),
            );
            fed.note_ready(&changes);
            polled.note_ready(&ReadyChanges::ALL);
            if tick % 4 == 3 {
                // Between ticks: chunks that just went live go out to the waiting player.
                fed.send_ready_chunks(&source, &fed_sink);
                polled.send_ready_chunks(&source, &polled_sink);
            } else {
                fed.send_next_chunks(&source, &fed_sink);
                polled.send_next_chunks(&source, &polled_sink);
            }
            if rng.next(3) != 0 {
                fed.batch_received(9.0);
                polled.batch_received(9.0);
            }
            let ready = source.0.borrow().clone();
            follow(&mut fed, &mut fed_held, &ready, tick);
            follow(&mut polled, &mut polled_held, &ready, tick);
            let take = |sink: &Sink| {
                std::mem::take(
                    &mut *sink
                        .0
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                )
            };
            assert_eq!(
                take(&fed_sink),
                take(&polled_sink),
                "seed {seed} tick {tick}"
            );
        }
        let mut in_view = 0;
        if let Some(view) = fed.view() {
            for x in -6..=6 {
                for z in -6..=6 {
                    let pos = ChunkPos::new(center.x + x, center.z + z);
                    if view.contains(pos, true) {
                        in_view += 1;
                        assert!(fed_held.contains(&pos), "seed {seed}: {pos:?} never sent");
                    }
                }
            }
        }
        assert!(in_view > 50, "seed {seed}: {in_view}");
    }
}

/// A chunk that goes out whole instead of its changes: it stays on the client meanwhile, its
/// light and that around it comes from the server until it is settled, and an acknowledgement
/// that may cross it sends it once more.
#[test]
fn a_chunk_goes_out_whole_until_light_and_predictions_are_settled() {
    let (at, beside, far) = (
        ChunkPos::new(0, 0),
        ChunkPos::new(1, 0),
        ChunkPos::new(3, 0),
    );
    let mut player = PlayerChunks::new(false);
    let sink = Sink::default();
    let source = Source::default();
    for x in -8..=8 {
        for z in -8..=8 {
            source.0.borrow_mut().insert(ChunkPos::new(x, z));
        }
    }
    player.update_view(at, 3, &sink);
    for _ in 0..20 {
        player.send_next_chunks(&source, &sink);
        player.batch_received(64.0);
    }
    assert!(!player.is_pending(at));
    let limit = 8 << 20;
    assert!(!player.goes_whole(at, 16 << 10, 0, limit), "room is left");
    assert!(player.goes_whole(at, 16 << 10, limit / 4, limit));
    assert!(!player.goes_whole(at, 100, limit / 4, limit), "small");
    assert!(player.goes_whole(at, 100, limit / 2, limit));

    player.send_whole(at, true);
    assert!(player.skips_changes(at) && !player.lacks_terrain(at));
    assert!(player.needs_light(beside) && !player.needs_light(far));
    // Settled light before the chunk went out does not count: the packet is encoded later.
    player.changes_broadcast(|_| false);
    assert!(!player.skips_changes(at) && player.needs_light(at));
    player.send_next_chunks(&source, &sink);
    assert!(!player.is_pending(at));
    player.changes_broadcast(|_| true);
    assert!(player.needs_light(beside), "its light is still computed");
    player.changes_broadcast(|_| false);
    assert!(!player.needs_light(beside));

    // The client predicted before it had the batch: the chunk goes out again. Not for a player
    // far away, and not once the batch is confirmed.
    player.changes_acknowledged(Some(far));
    assert!(!player.is_pending(at));
    player.changes_acknowledged(Some(at));
    assert!(player.is_pending(at));
    player.send_next_chunks(&source, &sink);
    player.changes_broadcast(|_| false);
    player.batch_received(64.0);
    player.batch_received(64.0);
    player.changes_acknowledged(None);
    assert!(!player.has_waiting_changes());
    player.changes_acknowledged(Some(at));
    assert!(!player.is_pending(at));
}

/// The client closes the editor of a sign whose chunk it gets again: the chunk waits for it, and
/// large changes go out as changes meanwhile. A plugin's refresh does not wait.
#[test]
fn the_chunk_of_an_edited_sign_waits_for_the_editor() {
    let at = ChunkPos::new(0, 0);
    let mut player = PlayerChunks::new(false);
    let sink = Sink::default();
    let source = Source::default();
    source.0.borrow_mut().insert(at);
    player.update_view(at, 3, &sink);
    player.send_next_chunks(&source, &sink);
    player.batch_received(64.0);
    assert!(!player.is_pending(at));

    let limit = 8 << 20;
    player.hold_for_editor(Some(at));
    player.send_whole(at, false);
    assert!(!player.goes_whole(at, 16 << 10, limit / 4, limit));
    assert!(player.goes_whole(at, 16 << 10, limit / 2, limit));
    player.send_next_chunks(&source, &sink);
    assert!(player.is_pending(at), "it waits");
    player.hold_for_editor(None);
    player.send_next_chunks(&source, &sink);
    assert!(!player.is_pending(at));
    player.batch_received(64.0);

    player.changes_broadcast(|_| false);
    player.changes_acknowledged(None);
    assert!(!player.has_waiting_changes());
    player.hold_for_editor(Some(at));
    player.resend(at);
    player.send_next_chunks(&source, &sink);
    assert!(!player.is_pending(at));
}
