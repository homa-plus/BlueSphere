use crate::state::player::ChunkView;
use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::java_long_set::JavaLongSet;

/// The chunks of one player: its view and the chunks waiting to be sent.
#[derive(Debug)]
pub struct PlayerChunks {
    pub(crate) view: Option<ChunkView>,
    pub(crate) pending: FxHashSet<ChunkPos>,
    /// The pending chunks that are ready, as Vanilla's `pendingChunks` holds them: its order
    /// breaks the ties between chunks as near.
    pub(crate) ordered: JavaLongSet,
    /// Pending chunks the client still has from an earlier send ([`PlayerChunks::resend`]).
    pub(crate) refreshing: FxHashSet<ChunkPos>,
    /// Pending chunks not in `ordered` whose readiness is to be checked: those that became
    /// pending and those the world reported as possibly ready
    /// ([`PlayerChunks::note_ready`]). A pending chunk outside it and `ordered` was not
    /// ready when last checked and has not become ready since.
    pub(crate) unchecked: FxHashSet<ChunkPos>,
    /// Every pending chunk is to be checked ([`ReadyChanges::all`]).
    pub(crate) check_all: bool,
    pub(crate) memory_connection: bool,
    /// All pending chunks go out at once (Vanilla's `memoryConnection`), not in batches.
    pub(crate) all_at_once: bool,
    pub(crate) desired_chunks_per_tick: f32,
    pub(crate) batch_quota: f32,
    pub(crate) unacknowledged_batches: i32,
    pub(crate) max_unacknowledged_batches: i32,
    /// Batches sent so far, wrapping.
    pub(crate) sent_batches: u32,
    /// Chunks sent whole instead of their changes, until the client has all of them.
    pub(crate) whole: FxHashMap<ChunkPos, WholeChunk>,
    /// The chunk of the sign the player edits ([`PlayerChunks::hold_for_editor`]).
    pub(crate) editing: Option<ChunkPos>,
    /// The batch [`PlayerChunks::choose_next_chunks`] chose, until it is sent.
    pub(crate) scratch: Vec<ChunkPos>,
    /// [`PlayerChunks::sent_radius`] by centre, until `pending` changes.
    pub(crate) sent_radius: Option<(ChunkPos, i32)>,
    /// The last step of the view centre (chunks; zero after a jump).
    pub(crate) motion: (i32, i32),
    /// Ticks since the view centre last moved.
    pub(crate) still_ticks: u32,
    /// `performance.chunks.fast-view-fill`.
    pub(crate) fast_fill: bool,
    /// `performance.chunks.min-chunks-per-tick`: the least chunks per tick, whatever the
    /// client's estimate.
    pub(crate) min_rate: f32,
    /// How much of `min_rate` holds: as much as the connection carries without a queue.
    pub(crate) floor: crate::state::player::chunk_floor::ChunkFloor,
    /// `performance.chunks.player-max-send-rate` in chunks per tick: the most a moving view
    /// gets; 0 = no limit.
    pub(crate) max_moving_rate: f32,
    /// Chunks sent since the last light broadcast whose packet held a light change not
    /// broadcast yet, with its [`ChunkSource::light_stamp`].
    pub(crate) sent_light: Vec<(ChunkPos, u64)>,
    /// The chunks sent (true) and forgotten (false) since [`PlayerChunks::take_reported`],
    /// for the plugin events of the player's tick; at most [`MAX_REPORTED`].
    pub(crate) reported: Vec<(ChunkPos, bool)>,
}

/// A chunk whose changes went or go out with the whole chunk.
#[derive(Debug, Default)]
pub(crate) struct WholeChunk {
    /// This tick's changes of the chunk are left out.
    pub(crate) skip: bool,
    /// Block changes were left out (not only light): the client did not light the chunks
    /// around for them.
    pub(crate) blocks: bool,
    /// The light of everything the chunk packet held is computed and sent.
    pub(crate) lit: bool,
    /// The number of the batch the chunk went out with; `None` while it waits.
    pub(crate) batch: Option<u32>,
    /// The client has the batch, and what it predicted before is acknowledged.
    pub(crate) settled: bool,
}
