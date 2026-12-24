//! The changed blocks whose light is still to update.

use std::mem;

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockMask, BlockPos, ChunkPos, SectionPos, jcast};

/// From this many changes on a section keeps them as a [`BlockMask`]: 512 bytes instead of 12
/// per change.
const MASK: usize = 64;

/// The changed blocks of one chunk whose light is to update: a list while they are few, a mask
/// for every section with many. Neither order nor repeats matter for the light.
#[derive(Debug)]
pub(super) enum RelightBlocks {
    List(Vec<BlockPos>),
    Sections(Box<Sections>),
}

/// The changes of a chunk with many in at least one section.
#[derive(Debug, Default)]
pub(super) struct Sections {
    /// Ordered by height.
    masks: Vec<(SectionPos, Box<BlockMask>)>,
    /// The changes in `masks`.
    masked: usize,
    /// The changes in other sections.
    list: Vec<BlockPos>,
}

impl Default for RelightBlocks {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

impl RelightBlocks {
    /// How many changes they are (a block that changed twice may count twice).
    pub(super) fn len(&self) -> usize {
        match self {
            Self::List(list) => list.len(),
            Self::Sections(sections) => sections.masked + sections.list.len(),
        }
    }

    /// Appends the changed blocks to `out`.
    pub(super) fn copy_to(&self, out: &mut Vec<BlockPos>) {
        match self {
            Self::List(list) => out.extend_from_slice(list),
            Self::Sections(sections) => {
                out.extend_from_slice(&sections.list);
                for (section, mask) in &sections.masks {
                    out.extend(mask.positions(*section));
                }
            }
        }
    }

    #[inline]
    fn push(&mut self, block: BlockPos) {
        match self {
            Self::List(list) => {
                list.push(block);
                if is_full(list) {
                    self.split();
                }
            }
            Self::Sections(sections) => sections.push(block),
        }
    }

    /// Adds a block of a section that has a mask, and whether it was missing there; `None`
    /// for another section.
    #[inline]
    fn insert(&mut self, block: BlockPos) -> Option<bool> {
        match self {
            Self::List(_) => None,
            Self::Sections(sections) => sections.insert(block),
        }
    }

    /// Moves the sections with many changes of a full list into masks.
    #[cold]
    fn split(&mut self) {
        let Self::List(list) = self else {
            return;
        };
        let counts = count_sections(list);
        if counts.iter().all(|&count| usize::from(count) < MASK) {
            return;
        }
        let mut sections = Sections {
            list: mem::take(list),
            ..Sections::default()
        };
        sections.split(&counts);
        *self = Self::Sections(Box::new(sections));
    }

    /// Adds the changed `blocks` of a section, `count` of them.
    fn push_section(&mut self, section: SectionPos, blocks: &BlockMask, count: usize) {
        if count < MASK {
            for block in blocks.positions(section) {
                self.push(block);
            }
            return;
        }
        if let Self::List(list) = self {
            *self = Self::Sections(Box::new(Sections {
                list: mem::take(list),
                ..Sections::default()
            }));
        }
        if let Self::Sections(sections) = self {
            sections.push_mask(section, Box::new(blocks.clone()), count);
        }
    }

    /// Adds the changes of `other`, which are of the same chunk.
    fn append(&mut self, mut other: Self) {
        if self.len() == 0 {
            *self = other;
            return;
        }
        if matches!(self, Self::List(_)) {
            mem::swap(self, &mut other);
        }
        // Two lists, or `self` has masks.
        let list = match other {
            Self::List(list) => list,
            Self::Sections(other) => {
                if let Self::Sections(sections) = self {
                    for (section, mask) in other.masks {
                        let count = mask.count();
                        sections.push_mask(section, mask, count);
                    }
                }
                other.list
            }
        };
        for block in list {
            self.push(block);
        }
    }
}

impl Sections {
    fn find(&self, y: i32) -> Result<usize, usize> {
        self.masks.binary_search_by_key(&y, |(at, _)| at.y)
    }

    /// Adds a block to the mask of its section; whether it was missing, `None` without a mask.
    #[inline]
    fn insert(&mut self, block: BlockPos) -> Option<bool> {
        let index = self.find(block.y >> 4).ok()?;
        let new = self.masks[index].1.insert(BlockMask::index(block));
        self.masked += usize::from(new);
        Some(new)
    }

    fn push(&mut self, block: BlockPos) {
        if self.insert(block).is_some() {
            return;
        }
        self.list.push(block);
        if is_full(&self.list) {
            self.split(&count_sections(&self.list));
        }
    }

    fn push_mask(&mut self, section: SectionPos, blocks: Box<BlockMask>, count: usize) {
        match self.find(section.y) {
            Ok(index) => self.masked += self.masks[index].1.insert_all(&blocks),
            Err(index) => {
                self.masked += count;
                self.masks.insert(index, (section, blocks));
            }
        }
    }

    /// Moves the changes of sections with a mask, or enough changes for one by the `counts` of
    /// the list, out of the list and gives back the room they took.
    fn split(&mut self, counts: &[u8; 256]) {
        let mut list = mem::take(&mut self.list);
        list.retain(|&block| {
            if usize::from(counts[slot(block)]) >= MASK
                && let Err(index) = self.find(block.y >> 4)
            {
                self.masks.insert(index, (block.section(), Box::default()));
            }
            self.insert(block).is_none()
        });
        list.shrink_to_fit();
        self.list = list;
    }
}

/// The section of a block among those of its chunk: they lie between -128 and 127.
#[inline]
fn slot(block: BlockPos) -> usize {
    jcast::index(block.y >> 4 & 255)
}

/// How many changes of `list` each section ([`slot`]) has, 255 for more. A block that changed
/// often counts as often: its section then gets a mask, smaller than its repeats.
fn count_sections(list: &[BlockPos]) -> [u8; 256] {
    let mut counts = [0u8; 256];
    for &block in list {
        let count = &mut counts[slot(block)];
        *count = count.saturating_add(1);
    }
    counts
}

/// Whether a list with many changes is about to grow: the time to look at its sections, again
/// each time it has doubled.
#[inline]
fn is_full(list: &Vec<BlockPos>) -> bool {
    list.len() >= MASK && list.len() == list.capacity()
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
    #[inline]
    pub(super) fn push(&mut self, chunk: ChunkPos, block: BlockPos) {
        let waiting = self.chunks.entry(chunk).or_default();
        if let Some(new) = waiting.insert(block) {
            self.blocks += usize::from(new);
            return;
        }
        let before = waiting.len();
        waiting.push(block);
        self.blocks = self.blocks - before + waiting.len();
    }

    /// Adds changed blocks of `chunk`.
    pub(super) fn add(&mut self, chunk: ChunkPos, blocks: Vec<BlockPos>) {
        if blocks.is_empty() {
            return;
        }
        self.change(chunk, |waiting| {
            if waiting.len() == 0 {
                let many = blocks.len() >= MASK;
                *waiting = RelightBlocks::List(blocks);
                if many {
                    waiting.split();
                }
            } else {
                for block in blocks {
                    waiting.push(block);
                }
            }
        });
    }

    /// Adds the changed `blocks` of a section, `count` of them.
    pub(super) fn add_section(&mut self, section: SectionPos, blocks: &BlockMask, count: usize) {
        if count > 0 {
            self.change(section.chunk(), |waiting| {
                waiting.push_section(section, blocks, count);
            });
        }
    }

    /// Adds the changes [`Self::take`] gave to those that came since.
    pub(super) fn give_back(&mut self, chunk: ChunkPos, blocks: RelightBlocks) {
        if blocks.len() > 0 {
            self.change(chunk, |waiting| waiting.append(blocks));
        }
    }

    /// Adds at least one change to those of `chunk`.
    #[inline]
    fn change(&mut self, chunk: ChunkPos, add: impl FnOnce(&mut RelightBlocks)) {
        let waiting = self.chunks.entry(chunk).or_default();
        let before = waiting.len();
        add(waiting);
        self.blocks = self.blocks - before + waiting.len();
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const CHUNK: ChunkPos = ChunkPos::new(-3, 7);

    fn section(y: i32) -> SectionPos {
        SectionPos::new(CHUNK.x, y, CHUNK.z)
    }

    fn mask(indices: impl IntoIterator<Item = usize>) -> BlockMask {
        let mut mask = BlockMask::EMPTY;
        for index in indices {
            mask.insert(index);
        }
        mask
    }

    fn positions(blocks: &RelightBlocks) -> Vec<BlockPos> {
        let mut positions = Vec::new();
        blocks.copy_to(&mut positions);
        positions
    }

    fn masks(queue: &RelightQueue) -> usize {
        match &queue.chunks[&CHUNK] {
            RelightBlocks::List(_) => 0,
            RelightBlocks::Sections(sections) => sections.masks.len(),
        }
    }

    /// The queue holds exactly `expected` and counts right.
    fn check(queue: &RelightQueue, expected: &BTreeSet<BlockPos>) {
        let blocks: Vec<BlockPos> = queue.chunks.get(&CHUNK).map(positions).unwrap_or_default();
        assert_eq!(&blocks.iter().copied().collect::<BTreeSet<_>>(), expected);
        assert_eq!(queue.blocks(), blocks.len());
        assert_eq!(queue.blocks_of(CHUNK), blocks.len());
        assert_eq!(queue.contains(CHUNK), !expected.is_empty());
    }

    #[test]
    fn a_section_gets_a_mask_at_64_changes() {
        for count in [63, 64, 65] {
            let expected = mask(0..count).positions(section(-4)).collect();
            let (mut single, mut whole) = (RelightQueue::default(), RelightQueue::default());
            for &block in &expected {
                single.push(CHUNK, block);
            }
            whole.add_section(section(-4), &mask(0..count), count);
            for queue in [&single, &whole] {
                check(queue, &expected);
                assert_eq!(masks(queue), usize::from(count >= MASK), "{count} changes");
            }
        }
        // Small edits need no more memory than a list alone.
        assert_eq!(size_of::<RelightBlocks>(), size_of::<Vec<BlockPos>>());
    }

    #[test]
    fn repeats_and_scattered_changes_stay_small() {
        let mut queue = RelightQueue::default();
        let block = section(0).origin();
        for _ in 0..10_000 {
            queue.push(CHUNK, block);
        }
        assert_eq!(queue.blocks(), 1);
        check(&queue, &BTreeSet::from([block]));

        let mut expected = BTreeSet::from([block]);
        for index in 0..MASK - 1 {
            // The lowest and highest section a world can have, and those between.
            for y in [-127, 126].into_iter().chain(0..24) {
                let block = BlockMask::position(section(y), index * 65);
                expected.insert(block);
                queue.push(CHUNK, block);
            }
        }
        check(&queue, &expected);
        // Only the section with the repeats.
        assert_eq!(masks(&queue), 1);
    }

    #[test]
    fn no_change_leaves_no_entry() {
        let mut queue = RelightQueue::default();
        queue.add(CHUNK, Vec::new());
        queue.add_section(section(0), &BlockMask::EMPTY, 0);
        queue.give_back(CHUNK, RelightBlocks::default());
        assert!(queue.is_empty());
        check(&queue, &BTreeSet::new());
    }

    #[test]
    fn returned_changes_join_the_new_ones() {
        let few = |y| mask(0..10).positions(section(y)).collect::<Vec<_>>();
        // Per side: a list, a mask, both of them.
        for old in 0..3 {
            for new in 0..3 {
                let mut queue = RelightQueue::default();
                let mut expected = BTreeSet::new();
                let mut fill = |queue: &mut RelightQueue, kind: usize, from: usize| {
                    if kind != 1 {
                        queue.add(CHUNK, few(1));
                        queue.add(CHUNK, few(2));
                        expected.extend(few(1).into_iter().chain(few(2)));
                    }
                    if kind != 0 {
                        let many = mask(from..from + 200);
                        queue.add_section(section(2), &many, 200);
                        expected.extend(many.positions(section(2)));
                    }
                };
                fill(&mut queue, old, 0);
                let taken = queue.take(CHUNK).unwrap();
                assert!(queue.is_empty() && queue.blocks() == 0);
                fill(&mut queue, new, 100);
                queue.give_back(CHUNK, taken);
                check(&queue, &expected);
                assert_eq!(masks(&queue), usize::from(old + new > 0));
            }
        }
    }

    #[test]
    fn random_changes_are_all_kept() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below as u64).unwrap()
        };
        for _ in 0..50 {
            let mut queue = RelightQueue::default();
            let mut expected = BTreeSet::new();
            let mut taken: Option<RelightBlocks> = None;
            for _ in 0..40 {
                let at = section(i32::try_from(random(6)).unwrap() - 4);
                let count = [1, 5, 63, 64, 300][random(5)];
                let blocks = mask((0..count).map(|_| random(4096)));
                expected.extend(blocks.positions(at));
                match random(3) {
                    0 => queue.add_section(at, &blocks, blocks.count()),
                    1 => queue.add(CHUNK, blocks.positions(at).collect()),
                    _ => blocks.positions(at).for_each(|b| queue.push(CHUNK, b)),
                }
                if random(8) == 0 {
                    match taken.take() {
                        Some(blocks) => queue.give_back(CHUNK, blocks),
                        None => taken = queue.take(CHUNK),
                    }
                }
            }
            if let Some(blocks) = taken {
                queue.give_back(CHUNK, blocks);
            }
            check(&queue, &expected);
        }
    }
}
