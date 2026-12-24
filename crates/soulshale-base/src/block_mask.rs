//! A set of blocks of one section, a bit per block.

use crate::jcast;
use crate::pos::{BlockPos, SectionPos};

/// A set of the 4096 blocks of a section by their index `(y * 16 + z) * 16 + x`. Many changed
/// blocks of a section take 512 bytes here instead of a position each.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlockMask([u64; 64]);

impl Default for BlockMask {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl BlockMask {
    /// No block.
    pub const EMPTY: Self = Self([0; 64]);

    /// The index of `pos` in its section, below 4096.
    #[inline]
    pub fn index(pos: BlockPos) -> usize {
        jcast::index((pos.y & 15) << 8 | (pos.z & 15) << 4 | (pos.x & 15))
    }

    /// Adds the block at `index` (below 4096); whether it was missing.
    #[inline]
    pub fn insert(&mut self, index: usize) -> bool {
        let (word, bit) = (&mut self.0[index >> 6], 1u64 << (index & 63));
        let new = *word & bit == 0;
        *word |= bit;
        new
    }

    /// Adds the blocks of `other`; how many were missing.
    #[inline]
    pub fn insert_all(&mut self, other: &Self) -> usize {
        let mut new = 0;
        for (word, &add) in self.0.iter_mut().zip(&other.0) {
            new += (add & !*word).count_ones() as usize;
            *word |= add;
        }
        new
    }

    /// Whether the block at `index` (below 4096) is in the set.
    #[inline]
    pub fn contains(&self, index: usize) -> bool {
        self.0[index >> 6] & (1 << (index & 63)) != 0
    }

    /// Number of blocks in the set.
    #[inline]
    pub fn count(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    /// Whether the set has no block.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&word| word == 0)
    }

    /// The columns (bit `x + z * 16`) of the blocks at local height `y` (below 16).
    #[inline]
    pub fn layer(&self, y: usize) -> [u64; 4] {
        std::array::from_fn(|i| self.0[y * 4 + i])
    }

    /// Takes the block at `index` (below 4096) out.
    #[inline]
    pub fn remove(&mut self, index: usize) {
        self.0[index >> 6] &= !(1 << (index & 63));
    }

    /// The indices in the set, ascending.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        Indices {
            words: &self.0,
            word: 0,
            bits: self.0[0],
        }
    }

    /// The position of the block at `index` (below 4096) of `section`.
    #[inline]
    pub fn position(section: SectionPos, index: usize) -> BlockPos {
        let origin = section.origin();
        BlockPos::new(
            origin.x | jcast::len(index & 15),
            origin.y | jcast::len(index >> 8),
            origin.z | jcast::len(index >> 4 & 15),
        )
    }

    /// The positions of the blocks in `section`, in ascending order of their index.
    #[inline]
    pub fn positions(&self, section: SectionPos) -> impl Iterator<Item = BlockPos> + '_ {
        self.iter().map(move |index| Self::position(section, index))
    }
}

/// The indices in a [`BlockMask`].
struct Indices<'a> {
    words: &'a [u64; 64],
    /// The word `bits` is the rest of.
    word: usize,
    bits: u64,
}

impl Iterator for Indices<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        while self.bits == 0 {
            self.word += 1;
            self.bits = *self.words.get(self.word)?;
        }
        let index = self.word << 6 | self.bits.trailing_zeros() as usize;
        self.bits &= self.bits - 1;
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_blocks_in_index_order() {
        let mut mask = BlockMask::default();
        assert!(mask.is_empty());
        let indices = [0, 1, 63, 64, 255, 256, 4095];
        for &index in indices.iter().rev() {
            assert!(mask.insert(index));
            assert!(!mask.insert(index));
        }
        assert!(mask.contains(255) && !mask.contains(254));
        assert_eq!(mask.count(), indices.len());
        assert_eq!(mask.iter().collect::<Vec<_>>(), indices);
        assert_eq!(mask.layer(0), [1 | 2 | 1 << 63, 1, 0, 1 << 63]);
        assert_eq!(mask.layer(1), [1, 0, 0, 0]);

        let mut more = BlockMask::default();
        for index in [1, 2, 4000] {
            more.insert(index);
        }
        assert_eq!(more.insert_all(&mask), indices.len() - 1);
        assert_eq!(more.insert_all(&mask), 0);
        assert_eq!(more.count(), indices.len() + 2);
        for index in indices {
            more.remove(index);
        }
        assert_eq!(more.iter().collect::<Vec<_>>(), [2, 4000]);

        let section = SectionPos::new(-2, -4, 3);
        let positions: Vec<BlockPos> = mask.positions(section).collect();
        assert_eq!(positions[0], section.origin());
        assert_eq!(positions[6], BlockPos::new(-17, -49, 63));
        for (pos, index) in positions.into_iter().zip(indices) {
            assert_eq!((pos.section(), BlockMask::index(pos)), (section, index));
        }
    }
}
