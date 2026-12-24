//! The changed blocks whose light is still to update.

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, ChunkPos};

/// The changed blocks of one chunk whose light is to update.
#[derive(Debug, Default)]
pub(super) struct RelightBlocks(Vec<BlockPos>);

impl RelightBlocks {
    /// How many changes they are (a block that changed twice may count twice).
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = BlockPos> + '_ {
        self.0.iter().copied()
    }
}

/// Changed blocks whose light is still to update, per chunk. A chunk has an entry only while it
/// has such blocks: it stays loaded as long ([`super::system::ChunkSystem::relight_reaches`]).
#[derive(Debug, Default)]
pub(super) struct RelightQueue {
    chunks: FxHashMap<ChunkPos, RelightBlocks>,
    /// The changes of all chunks.
    blocks: usize,
}

impl RelightQueue {
    pub(super) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// How many changes wait, in all chunks.
    pub(super) fn blocks(&self) -> usize {
        self.blocks
    }

    /// How many chunks have changes.
    pub(super) fn len(&self) -> usize {
        self.chunks.len()
    }

    pub(super) fn contains(&self, chunk: ChunkPos) -> bool {
        self.chunks.contains_key(&chunk)
    }

    pub(super) fn chunks(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.chunks.keys().copied()
    }

    /// Adds a changed block of `chunk`.
    pub(super) fn push(&mut self, chunk: ChunkPos, block: BlockPos) {
        self.chunks.entry(chunk).or_default().0.push(block);
        self.blocks += 1;
    }

    /// Adds changed blocks of `chunk`.
    pub(super) fn add(&mut self, chunk: ChunkPos, blocks: Vec<BlockPos>) {
        self.give_back(chunk, RelightBlocks(blocks));
    }

    /// Adds the changes [`Self::take`] gave to those that came since.
    pub(super) fn give_back(&mut self, chunk: ChunkPos, mut blocks: RelightBlocks) {
        if blocks.0.is_empty() {
            return;
        }
        self.blocks += blocks.len();
        let entry = self.chunks.entry(chunk).or_default();
        if entry.0.is_empty() {
            *entry = blocks;
        } else {
            entry.0.append(&mut blocks.0);
        }
    }

    /// Takes the changes of `chunk` out.
    pub(super) fn take(&mut self, chunk: ChunkPos) -> Option<RelightBlocks> {
        let blocks = self.chunks.remove(&chunk)?;
        self.blocks -= blocks.len();
        Some(blocks)
    }

    /// How many changes `chunk` has.
    pub(super) fn blocks_of(&self, chunk: ChunkPos) -> usize {
        self.chunks.get(&chunk).map_or(0, RelightBlocks::len)
    }
}
