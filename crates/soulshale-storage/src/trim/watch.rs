//! Keeps a trim from removing what the game saved meanwhile. A world's store is wrapped in a
//! [`WatchedStore`]; a trim registers the chunks it reads ([`Watch::claim`]) before it reads
//! them. Every write of a registered chunk by anyone else marks it touched, and a trim's
//! removal (or an undo's write) happens under the same lock only for untouched chunks
//! ([`Watch::change_untouched`]). A save submitted before the claim is seen by the trim's read
//! (read-your-writes); one submitted after it either marks the chunk, which is then left
//! alone, or is ordered after the removal and wins. While no trim runs, a write costs one
//! uncontended lock per batch.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;
use soulshale_chunk::store::{
    ChunkStore, CompletionTarget, Priority, RoundView, StoreOp, Stream, Token,
};

use super::trash::RunDir;

#[derive(Debug, Default)]
struct State {
    watched: FxHashSet<ChunkPos>,
    touched: FxHashSet<ChunkPos>,
}

/// An undo file whose note ([`super::trash::mark_doubt`]) is still there although it is known
/// what became of its chunks: the world could not be saved, or the file not be written.
#[derive(Debug)]
pub(super) struct Unsettled {
    /// The undo file.
    pub(super) file: PathBuf,
    /// Its chunks that are in the world.
    pub(super) in_world: FxHashSet<ChunkPos>,
    /// The world changed: its files must have that first.
    pub(super) changed: bool,
}

/// The chunks a trim works on in one world, shared with the world's [`WatchedStore`].
pub struct Watch {
    state: Mutex<State>,
    /// Held by whoever changes the world's stored chunks or its undo stores ([`Watch::alone`]).
    changing: Mutex<Vec<Unsettled>>,
    /// Held while files of the world or its undo stores are written ([`Watch::files`]).
    writing: Mutex<()>,
    /// The world goes or is gone ([`Watch::close`]).
    closed: AtomicBool,
    /// The wrapped store: the trim's own writes bypass the watch.
    inner: Arc<dyn ChunkStore>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

impl Watch {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One removal, undo or deletion of an undo store at a time: two of them would end each
    /// other's claims and rewrite each other's undo files. Held before any other lock, never on
    /// the world's owner. It holds the undo files still to settle.
    pub(super) fn alone(&self) -> MutexGuard<'_, Vec<Unsettled>> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Watch::alone`] that gives up after `limit`.
    fn alone_within(&self, limit: Duration) -> Option<MutexGuard<'_, Vec<Unsettled>>> {
        let since = soulshale_platform::time::now();
        loop {
            match self.changing.try_lock() {
                Ok(alone) => return Some(alone),
                Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if since.elapsed() > limit => return None,
                Err(TryLockError::WouldBlock) => {
                    soulshale_platform::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    /// Deletes `run` and its undo store, not under a removal: that deletes chunks because the
    /// undo store has them.
    ///
    /// # Errors
    /// When the folder cannot be deleted, or a removal or undo does not end within `limit`.
    pub fn remove_run(&self, run: &RunDir, limit: Duration) -> io::Result<()> {
        let busy = || io::Error::new(io::ErrorKind::TimedOut, "a trim or undo of the world runs");
        let mut unsettled = self.alone_within(limit).ok_or_else(busy)?;
        self.files(|| run.remove())
            .unwrap_or_else(|| Err(io::Error::other("the world is being unloaded")))?;
        unsettled.retain(|u| !u.file.starts_with(&run.path));
        Ok(())
    }

    /// Runs `write`, which writes files of the world or its undo stores; `None` once the world
    /// is closed: the files may belong to the same world opened again.
    pub(super) fn files<T>(&self, write: impl FnOnce() -> T) -> Option<T> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        (!self.closed.load(Ordering::Acquire)).then(write)
    }

    /// The world goes: no trim changes it, its files or its undo stores any more once this
    /// returns. It waits for one file being written, not for a trim.
    pub fn close(&self) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let _state = self.lock();
        self.closed.store(true, Ordering::Release);
    }

    /// Watches `positions` from now on (before they are read).
    pub fn claim(&self, positions: &[ChunkPos]) {
        let mut state = self.lock();
        for &pos in positions {
            state.watched.insert(pos);
            state.touched.remove(&pos);
        }
    }

    /// Stops watching `positions`.
    pub fn release(&self, positions: &[ChunkPos]) {
        let mut state = self.lock();
        for pos in positions {
            state.watched.remove(pos);
            state.touched.remove(pos);
        }
    }

    /// Submits `ops(pos)` to the store for each of `positions` that nobody else wrote since it
    /// was claimed, all under the lock; returns those positions. The results go to `to` with
    /// batch `token`, in the order of the returned positions.
    pub fn change_untouched(
        &self,
        positions: &[ChunkPos],
        ops: &mut dyn FnMut(ChunkPos) -> Vec<StoreOp>,
        token: Token,
        to: CompletionTarget,
    ) -> Vec<ChunkPos> {
        let state = self.lock();
        if self.closed.load(Ordering::Acquire) {
            return Vec::new();
        }
        let free: Vec<ChunkPos> = positions
            .iter()
            .copied()
            .filter(|pos| state.watched.contains(pos) && !state.touched.contains(pos))
            .collect();
        let batch: Vec<StoreOp> = free.iter().flat_map(|&pos| ops(pos)).collect();
        if !batch.is_empty() {
            self.inner.submit(token, batch, Priority::Background, to);
        }
        drop(state);
        free
    }
}

/// A world's store that tells its [`Watch`] about writes ([`Watch`]).
pub struct WatchedStore {
    inner: Arc<dyn ChunkStore>,
    watch: Arc<Watch>,
}

impl std::fmt::Debug for WatchedStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchedStore").finish_non_exhaustive()
    }
}

impl WatchedStore {
    /// Wraps `inner`; trims of the world use the returned [`Watch`].
    pub fn wrap(inner: Arc<dyn ChunkStore>) -> (Arc<dyn ChunkStore>, Arc<Watch>) {
        let watch = Arc::new(Watch {
            state: Mutex::default(),
            changing: Mutex::default(),
            writing: Mutex::default(),
            closed: AtomicBool::new(false),
            inner: Arc::clone(&inner),
        });
        let store = Arc::new(WatchedStore {
            inner,
            watch: Arc::clone(&watch),
        });
        (store, watch)
    }
}

#[deny(
    clippy::missing_trait_methods,
    reason = "a wrapper: a default here would hide the inner one's answer"
)]
impl ChunkStore for WatchedStore {
    fn submit(&self, token: Token, ops: Vec<StoreOp>, priority: Priority, to: CompletionTarget) {
        let writes = ops
            .iter()
            .any(|op| matches!(op, StoreOp::Put { .. } | StoreOp::Delete(_)));
        if !writes {
            self.inner.submit(token, ops, priority, to);
            return;
        }
        let mut state = self.watch.lock();
        if !state.watched.is_empty() {
            for op in &ops {
                if let StoreOp::Put { key, .. } | StoreOp::Delete(key) = op
                    && state.watched.contains(&key.pos)
                {
                    state.touched.insert(key.pos);
                }
            }
        }
        // Submitted under the lock: a trim's removal is ordered before or after it as a whole.
        self.inner.submit(token, ops, priority, to);
        drop(state);
    }

    fn cancel(&self, token: Token) {
        self.inner.cancel(token);
    }

    fn commit(&self, round: u64, to: CompletionTarget) {
        self.inner.commit(round, to);
    }

    fn pin(&self, round: u64) -> io::Result<Box<dyn RoundView>> {
        self.inner.pin(round)
    }

    fn backlog(&self) -> usize {
        self.inner.backlog()
    }

    fn release_memory(&self) {
        self.inner.release_memory();
    }

    fn compact(&self, stream: Stream, region: (i32, i32)) -> io::Result<Option<(u64, u64)>> {
        self.inner.compact(stream, region)
    }
}
