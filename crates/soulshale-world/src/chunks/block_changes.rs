//! The blocks of a world changed since the last tick's packets, in change order.

use soulshale_base::{BlockMask, BlockPos, ChunkPos, SectionPos};

/// Changed blocks in change order. A section written as a whole is one entry with a bit per
/// block instead of a position each; its blocks count in ascending index order.
#[derive(Debug, Default)]
pub struct BlockChanges {
    blocks: Vec<BlockPos>,
    sections: Vec<ChangedSection>,
}

#[derive(Debug)]
struct ChangedSection {
    /// How many of [`BlockChanges::blocks`] changed before it.
    after: usize,
    section: SectionPos,
    mask: BlockMask,
}

/// A place in [`BlockChanges`] ([`BlockChanges::mark`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockChangeMark {
    blocks: usize,
    sections: usize,
}

impl BlockChanges {
    /// Records one changed block.
    #[inline]
    pub(super) fn push(&mut self, pos: BlockPos) {
        self.blocks.push(pos);
    }

    /// Records the changed blocks of a section at once.
    pub(super) fn push_section(&mut self, section: SectionPos, mask: BlockMask) {
        self.sections.push(ChangedSection {
            after: self.blocks.len(),
            section,
            mask,
        });
    }

    /// The end of the changes recorded so far.
    #[inline]
    pub fn mark(&self) -> BlockChangeMark {
        BlockChangeMark {
            blocks: self.blocks.len(),
            sections: self.sections.len(),
        }
    }

    /// Every block changed after `mark`, in change order.
    pub fn since(&self, mark: BlockChangeMark) -> impl Iterator<Item = BlockPos> + '_ {
        let sections = self.sections.get(mark.sections..).unwrap_or_default();
        let blocks = |from: usize, to: usize| {
            let blocks = self.blocks.get(from..to).unwrap_or_default();
            blocks.iter().copied()
        };
        let last = sections.last().map_or(mark.blocks, |entry| entry.after);
        let mut from = mark.blocks;
        sections
            .iter()
            .flat_map(move |entry| {
                let before = blocks(from, entry.after);
                from = entry.after;
                before.chain(entry.mask.positions(entry.section))
            })
            .chain(blocks(last, self.blocks.len()))
    }

    /// Every changed block, in change order.
    pub fn positions(&self) -> impl Iterator<Item = BlockPos> + '_ {
        self.since(BlockChangeMark::default())
    }

    /// The chunks with changed blocks; a chunk may come up more than once.
    pub fn chunks(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        let sections = self.sections.iter().map(|entry| entry.section.chunk());
        self.blocks.iter().map(|pos| pos.chunk()).chain(sections)
    }

    /// Forgets the changes and keeps the memory.
    pub fn clear(&mut self) {
        self.blocks.clear();
        self.sections.clear();
    }

    /// Gives back memory not in use.
    pub fn shrink_to_fit(&mut self) {
        self.blocks.shrink_to_fit();
        self.sections.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_keep_their_place() {
        let section = SectionPos::new(1, -1, 0);
        let mut mask = BlockMask::EMPTY;
        mask.insert(300);
        mask.insert(5);
        let of_section = [5, 300].map(|index| BlockMask::position(section, index));
        let block = |x| BlockPos::new(x, 0, 0);

        let mut changes = BlockChanges::default();
        assert_eq!(changes.positions().count(), 0);
        changes.push(block(1));
        let first = changes.mark();
        changes.push(block(2));
        changes.push_section(section, mask.clone());
        let second = changes.mark();
        changes.push_section(section, mask);
        changes.push(block(3));

        let all = [
            &[block(1), block(2)],
            &of_section[..],
            &of_section[..],
            &[block(3)],
        ]
        .concat();
        assert_eq!(changes.positions().collect::<Vec<_>>(), all);
        assert_eq!(changes.since(first).collect::<Vec<_>>(), all[1..]);
        assert_eq!(changes.since(second).collect::<Vec<_>>(), all[4..]);
        assert_eq!(changes.since(changes.mark()).count(), 0);
        assert_eq!(
            changes.chunks().filter(|&c| c == section.chunk()).count(),
            2
        );
        changes.clear();
        assert_eq!(changes.since(second).count(), 0);
    }
}
