//! The changed blocks whose light is still to update.

use std::mem;

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockMask, BlockPos, ChunkPos, SectionPos};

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

    /// Moves the sections with many changes of a full list into masks.
    #[cold]
    fn split(&mut self) {
        *self = match mem::take(self) {
            Self::List(list) => {
                let mut sections = Sections {
                    list,
                    ..Sections::default()
                };
                sections.split();
                if sections.masks.is_empty() {
                    Self::List(sections.list)
                } else {
                    Self::Sections(Box::new(sections))
                }
            }
            sections @ Self::Sections(_) => sections,
        };
    }

    /// Adds the changed blocks of a section.
    fn push_section(&mut self, section: SectionPos, blocks: &BlockMask) {
        if let Self::List(list) = self {
            if blocks.count() < MASK {
                for block in blocks.positions(section) {
                    self.push(block);
                }
                return;
            }
            *self = Self::Sections(Box::new(Sections {
                list: mem::take(list),
                ..Sections::default()
            }));
        }
        if let Self::Sections(sections) = self {
            sections.push_section(section, blocks);
        }
    }

    /// Adds the changes of `other`, which are of the same chunk.
    fn append(&mut self, mut other: Self) {
        if self.len() == 0 {
            *self = other;
            return;
        }
        if matches!((&*self, &other), (Self::List(_), Self::Sections(_))) {
            mem::swap(self, &mut other);
        }
        let list = match other {
            Self::List(list) => list,
            Self::Sections(sections) => {
                for (section, mask) in &sections.masks {
                    self.push_section(*section, mask);
                }
                sections.list
            }
        };
        for block in list {
            self.push(block);
        }
    }
}

impl Sections {
    fn find(&self, section: SectionPos) -> Result<usize, usize> {
        self.masks.binary_search_by_key(&section.y, |(at, _)| at.y)
    }

    fn push(&mut self, block: BlockPos) {
        if let Ok(index) = self.find(block.section()) {
            self.masked += usize::from(self.masks[index].1.insert(BlockMask::index(block)));
            return;
        }
        self.list.push(block);
        if is_full(&self.list) {
            self.split();
        }
    }

    fn push_section(&mut self, section: SectionPos, blocks: &BlockMask) {
        match self.find(section) {
            Ok(index) => self.masked += self.masks[index].1.insert_all(blocks),
            Err(index) => {
                let count = blocks.count();
                if count < MASK {
                    for block in blocks.positions(section) {
                        self.push(block);
                    }
                    return;
                }
                self.masks
                    .insert(index, (section, Box::new(blocks.clone())));
                self.masked += count;
            }
        }
    }

    /// Moves the changes of sections with a mask or enough changes for one out of the list,
    /// drops the repeats of the others, and leaves the list room to double.
    fn split(&mut self) {
        let mut list = mem::take(&mut self.list);
        // By section, as all are of one chunk.
        list.sort_unstable_by_key(|pos| pos.y << 8 | (pos.z & 15) << 4 | (pos.x & 15));
        list.dedup();
        let mut left = 0;
        let mut from = 0;
        while let Some(section) = list.get(from).map(|block| block.section()) {
            let count = list[from..].partition_point(|block| block.section() == section);
            let blocks = from..from + count;
            from += count;
            if count >= MASK || self.find(section).is_ok() {
                let mut mask = BlockMask::EMPTY;
                for block in &list[blocks] {
                    mask.insert(BlockMask::index(*block));
                }
                self.push_section(section, &mask);
            } else {
                list.copy_within(blocks, left);
                left += count;
            }
        }
        list.truncate(left);
        list.reserve(left.max(MASK / 2));
        self.list = list;
    }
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
        self.change(chunk, |waiting| waiting.push(block));
    }

    /// Adds changed blocks of `chunk`.
    pub(super) fn add(&mut self, chunk: ChunkPos, blocks: Vec<BlockPos>) {
        if blocks.is_empty() {
            return;
        }
        self.change(chunk, |waiting| {
            if waiting.len() == 0 && blocks.len() < MASK {
                *waiting = RelightBlocks::List(blocks);
            } else {
                for block in blocks {
                    waiting.push(block);
                }
            }
        });
    }

    /// Adds the blocks of a section with the indices `changed` ([`BlockMask::index`]), at most
    /// `count`.
    pub(super) fn add_section(
        &mut self,
        section: SectionPos,
        count: usize,
        changed: impl Iterator<Item = usize>,
    ) {
        if count < MASK {
            let mut blocks = Vec::new();
            changed.for_each(|index| blocks.push(BlockMask::position(section, index)));
            self.add(section.chunk(), blocks);
            return;
        }
        let mut blocks = BlockMask::EMPTY;
        changed.for_each(|index| {
            blocks.insert(index);
        });
        if !blocks.is_empty() {
            self.change(section.chunk(), |waiting| {
                waiting.push_section(section, &blocks);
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
            whole.add_section(section(-4), count, 0..count);
            for queue in [&single, &whole] {
                check(queue, &expected);
                assert_eq!(masks(queue), usize::from(count >= MASK), "{count} changes");
            }
        }
        // Small edits need no more memory than a list alone.
        assert_eq!(size_of::<RelightBlocks>(), size_of::<Vec<BlockPos>>());
    }

    #[test]
    fn repeats_and_scattered_changes_stay_a_short_list() {
        let mut queue = RelightQueue::default();
        let block = section(0).origin();
        for _ in 0..10_000 {
            queue.push(CHUNK, block);
        }
        assert!(queue.blocks() <= MASK);
        check(&queue, &BTreeSet::from([block]));

        let mut expected = BTreeSet::from([block]);
        for index in 0..MASK - 1 {
            for y in 0..24 {
                let block = BlockMask::position(section(y), index * 65);
                expected.insert(block);
                queue.push(CHUNK, block);
            }
        }
        check(&queue, &expected);
        assert_eq!(masks(&queue), 0);
    }

    #[test]
    fn no_change_leaves_no_entry() {
        let mut queue = RelightQueue::default();
        queue.add(CHUNK, Vec::new());
        queue.add_section(section(0), 4096, 0..0);
        queue.add_section(section(0), 1, 0..0);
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
                        queue.add_section(section(2), 200, many.iter());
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
                    0 => queue.add_section(at, blocks.count(), blocks.iter()),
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
