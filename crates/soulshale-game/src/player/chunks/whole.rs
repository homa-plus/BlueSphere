//! Chunks a player gets whole instead of their changes. Block changes, block entity data and
//! light updates go out as they happen, whatever the connection carries; chunk packets wait for the client's
//! batches. While much is queued for a connection, a large change is left out and its chunk
//! goes out again as a chunk packet, which holds the state of that time.
//!
//! The client treats a chunk packet differently from the changes it replaces, so the server
//! remembers such a chunk (`WholeChunk` of the player's state) until nothing of that is left:
//!
//! - It lights the changes it gets itself, but not the blocks of a chunk packet. The light the
//!   server computes for them later goes out as light updates, also to the chunks around.
//! - Acknowledging a predicted block change puts back the block the client had when it
//!   predicted, unless a block change came for it since. A chunk packet does not count, so a
//!   chunk that crossed a prediction on the way goes out once more after the acknowledgement.
//! - A chunk packet replaces the chunk's block entities, and the client closes the editor of a
//!   sign that is gone. The chunk of a sign the player edits waits until the editor is closed.

use soulshale_base::ChunkPos;

use super::PlayerChunks;

/// The largest updates of a chunk in a tick that count as small ([`PlayerChunks::goes_whole`]):
/// about what a player's own building, redstone or a small explosion changes, a fraction of a
/// chunk packet.
const SMALL_UPDATES: usize = 1024;

impl PlayerChunks {
    /// Whether a tick's `bytes` of block changes and block entity data of `pos` go out with the whole chunk instead,
    /// for a connection that has `queued` of at most `limit` bytes waiting. Small changes stay
    /// changes up to half of the limit, so the client's own actions show at once; large ones up
    /// to the quarter at which chunks wait as well, and not while the chunk is to go out
    /// again anyway. All changes around a sign the player edits count as small.
    pub fn goes_whole(&self, pos: ChunkPos, bytes: usize, queued: usize, limit: usize) -> bool {
        let after = queued.saturating_add(bytes);
        if bytes <= SMALL_UPDATES || self.editing == Some(pos) {
            return after > limit / 2;
        }
        after > limit / 4 || self.refreshing.contains(&pos) || self.whole.contains_key(&pos)
    }

    /// The player edits a sign in the chunk `editing`, if any: the chunk does not go out whole
    /// until the editor is closed.
    pub fn hold_for_editor(&mut self, editing: Option<ChunkPos>) {
        self.editing = editing;
    }

    /// Whether [`Self::goes_whole`] can be true for a large change without a backlog.
    pub fn has_waiting_changes(&self) -> bool {
        !self.refreshing.is_empty() || !self.whole.is_empty()
    }

    /// Leaves out this tick's changes of a chunk the client has and sends the chunk again with
    /// a later batch; `blocks`: block changes are among them.
    pub fn send_whole(&mut self, pos: ChunkPos, blocks: bool) {
        if !self.resend(pos) {
            return;
        }
        let whole = self.whole.entry(pos).or_default();
        whole.skip = true;
        whole.blocks |= blocks;
        whole.lit = false;
        whole.batch = None;
        whole.settled = false;
    }

    /// Whether this tick's changes of `pos` are left out ([`Self::send_whole`]).
    pub fn skips_changes(&self, pos: ChunkPos) -> bool {
        self.whole.get(&pos).is_some_and(|w| w.skip)
    }

    /// Whether the client lacks the light of changes in or around `pos` it did not get as
    /// changes: it needs the light update of `pos` even inside its view.
    pub fn needs_light(&self, pos: ChunkPos) -> bool {
        if self.whole.is_empty() {
            return false;
        }
        (-1..=1).any(|dz: i32| {
            (-1..=1).any(|dx: i32| {
                let at = ChunkPos::new(pos.x.saturating_add(dx), pos.z.saturating_add(dz));
                self.whole
                    .get(&at)
                    .is_some_and(|w| !w.lit && (w.blocks || at == pos))
            })
        })
    }

    /// The chunk at `pos` goes out with the batch that is sent next.
    pub(super) fn whole_sent(&mut self, pos: ChunkPos, batch: u32) {
        if let Some(whole) = self.whole.get_mut(&pos) {
            whole.batch = Some(batch);
        }
    }

    /// After a tick's broadcast; `relights`: whether light changes of a chunk may still come.
    pub fn changes_broadcast(&mut self, relights: impl Fn(ChunkPos) -> bool) {
        self.sent_light.clear();
        if self.whole.is_empty() {
            return;
        }
        self.whole.retain(|&pos, whole| {
            whole.skip = false;
            whole.lit |= whole.batch.is_some() && !relights(pos);
            !(whole.lit && whole.settled)
        });
        self.release_whole();
    }

    /// After a tick's block change acknowledgement, if any went out (`acknowledged`, with the
    /// player's chunk): the chunks in reach the client had not confirmed yet when it predicted
    /// go out once more.
    pub fn changes_acknowledged(&mut self, acknowledged: Option<ChunkPos>) {
        if self.whole.is_empty() {
            return;
        }
        let near = |pos: ChunkPos| {
            acknowledged.is_some_and(|at| pos.x.abs_diff(at.x) <= 1 && pos.z.abs_diff(at.z) <= 1)
        };
        let again: Vec<ChunkPos> = self
            .whole
            .iter()
            .filter(|&(&pos, w)| w.batch.is_some() && !w.settled && near(pos))
            .map(|(&pos, _)| pos)
            .collect();
        for pos in again {
            self.send_whole(pos, false);
            if let Some(whole) = self.whole.get_mut(&pos) {
                whole.skip = false;
            }
        }
        let open = u32::try_from(self.unacknowledged_batches).unwrap_or(0);
        let sent = self.sent_batches;
        self.whole.retain(|_, whole| {
            whole.settled |= whole
                .batch
                .is_some_and(|batch| sent.wrapping_sub(batch) >= open);
            !(whole.lit && whole.settled)
        });
        self.release_whole();
    }

    /// Gives back the memory of a large edit.
    fn release_whole(&mut self) {
        if self.whole.is_empty() {
            self.whole = soulshale_base::hash::FxHashMap::default();
        }
    }
}
