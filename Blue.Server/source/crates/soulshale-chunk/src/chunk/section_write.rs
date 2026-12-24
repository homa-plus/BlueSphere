//! Writing many blocks of one section: compared with the old blocks first, then stored block by
//! block or, when many change, as a new container at once.
#![allow(
    clippy::cast_possible_truncation,
    reason = "places in a section and heights of a chunk"
)]

use std::sync::Arc;

use soulshale_base::{BlockMask, jcast};

use super::Chunk;
use crate::container::PalettedContainer;
use crate::facts::{self, BlockStateId};
use crate::heightmap::HeightmapKind;
use crate::section::Section;

/// From this many changed blocks on a section is built anew instead of written block by block:
/// there both cost the same (`chunk/section_write` benchmarks).
const BULK: usize = 256;

/// A write of one section compared with its old blocks ([`Chunk::compare_section`]): which
/// blocks change, and the states before and after.
#[derive(Debug)]
pub struct SectionWrite {
    section: usize,
    old: [BlockStateId; 4096],
    new: [BlockStateId; 4096],
    changed: BlockMask,
    count: usize,
    /// Blocks other than air after the write.
    non_air: u16,
}

impl Default for SectionWrite {
    fn default() -> Self {
        Self {
            section: 0,
            old: [0; 4096],
            new: [0; 4096],
            changed: BlockMask::EMPTY,
            count: 0,
            non_air: 0,
        }
    }
}

impl SectionWrite {
    /// Number of blocks that change.
    #[inline]
    pub fn count(&self) -> usize {
        self.count
    }

    /// The blocks that change.
    #[inline]
    pub fn changed(&self) -> &BlockMask {
        &self.changed
    }

    /// Whether so many blocks change that the section is replaced as a whole; one mask then
    /// records the change in less space than its positions.
    #[inline]
    pub fn is_bulk(&self) -> bool {
        self.count >= BULK
    }

    /// The blocks that change, by ascending index: index, state before, state after.
    #[inline]
    pub fn changes(&self) -> impl Iterator<Item = (usize, BlockStateId, BlockStateId)> + '_ {
        self.changed
            .iter()
            .map(|entry| (entry, self.old[entry], self.new[entry]))
    }
}

impl Chunk {
    /// Finds what [`Self::set_block`] on every block of section `index` in entry order
    /// (`(y << 8) | (z << 4) | x`) would change: `new(entry)` gives the state or `None` to keep
    /// the block. Returns the number of blocks that change; [`Self::apply_section`] writes them.
    pub fn compare_section(
        &self,
        index: usize,
        mut new: impl FnMut(usize) -> Option<BlockStateId>,
        write: &mut SectionWrite,
    ) -> usize {
        self.section_blocks(index).copy_to(&mut write.old);
        let mut non_air = match &self.dense {
            Some(dense) => dense.non_air(index),
            None => self.sections[index].summary().non_air,
        };
        write.section = index;
        write.changed = BlockMask::EMPTY;
        write.count = 0;
        let is_air = |state| facts::block_flags(state) & facts::AIR != 0;
        for (entry, (&old, slot)) in write.old.iter().zip(&mut write.new).enumerate() {
            *slot = old;
            let Some(state) = new(entry).filter(|&state| state != old) else {
                continue;
            };
            let air = is_air(state);
            // As `set_block`: air into a section of only air changes nothing.
            if non_air == 0 && air {
                continue;
            }
            non_air = non_air
                .wrapping_add(u16::from(!air))
                .wrapping_sub(u16::from(!is_air(old)));
            *slot = state;
            write.changed.insert(entry);
            write.count += 1;
        }
        write.non_air = non_air;
        write.count
    }

    /// Makes the changes of `write`, which [`Self::compare_section`] found in the blocks this
    /// chunk still has; summary and heightmaps follow as with [`Self::set_block`]. The palette
    /// may be smaller and in another order than single writes leave it.
    pub fn apply_section(&mut self, write: &SectionWrite) {
        if write.is_bulk() {
            self.store_section(write);
            self.follow_heightmaps(write);
            return;
        }
        let bottom = self.min_y() + jcast::len(write.section * 16);
        for (entry, _, state) in write.changes() {
            let (x, y, z) = local(entry);
            self.set_block(x, bottom + y.cast_signed(), z, state);
        }
    }

    /// [`Self::compare_section`] and the write in one, for writers of whole chunks: the
    /// heightmaps do not follow, call [`Self::prime_live_heightmaps`] once after the last
    /// section. Whether a block changed.
    pub fn write_section_blocks(
        &mut self,
        index: usize,
        new: impl FnMut(usize) -> Option<BlockStateId>,
    ) -> bool {
        let mut write = SectionWrite::default();
        let changed = self.compare_section(index, new, &mut write) > 0;
        if changed {
            self.store_section(&write);
        }
        changed
    }

    /// Stores the blocks of `write` with the section's summary; the heightmaps do not follow.
    fn store_section(&mut self, write: &SectionWrite) {
        self.sky_sources_changed(write);
        let index = write.section;
        if let Some(dense) = &mut self.dense {
            let (states, count) = dense.section_mut(index);
            for (entry, &value) in write.new.iter().enumerate() {
                // dense order: (z << 8) | (x << 4) | y
                states[((entry & 0xF0) << 4) | ((entry & 15) << 4) | (entry >> 8)] = value;
            }
            *count = write.non_air;
            return;
        }
        let slot = &mut self.sections[index];
        if !write.is_bulk() {
            let section = Arc::make_mut(slot);
            for (entry, _, state) in write.changes() {
                let (x, y, z) = local(entry);
                section.set_block(x, y, z, state);
            }
        } else if let Some(own) = Arc::get_mut(slot) {
            own.replace_blocks(&write.new);
        } else {
            // A snapshot keeps the old section: its blocks need no copy.
            *slot = Arc::new(Section::from_containers(
                PalettedContainer::from_values(&write.new),
                slot.biomes().clone(),
            ));
        }
        self.hot.refresh(index, slot);
    }

    /// Tells the sky light sources the highest changed block of every column; one below it
    /// would add nothing.
    fn sky_sources_changed(&mut self, write: &SectionWrite) {
        if self.sky_sources.get().is_none() {
            return;
        }
        let mut open = [u64::MAX; 4];
        for y in (0..16).rev() {
            for (word, (open, layer)) in open.iter_mut().zip(write.changed.layer(y)).enumerate() {
                for column in columns(word, *open & layer) {
                    self.sky_sources.changed(column, write.section * 16 + y);
                }
                *open &= !layer;
            }
        }
    }

    /// The live heightmaps after [`Self::store_section`]: a column changes only if its highest
    /// block was not above the section.
    fn follow_heightmaps(&mut self, write: &SectionWrite) {
        let bottom = write.section * 16;
        let changed = (0..16).fold([0u64; 4], |all, y| {
            let layer = write.changed.layer(y);
            std::array::from_fn(|word| all[word] | layer[word])
        });
        for kind in HeightmapKind::LIVE {
            let Some(map) = self.heightmaps.get_mut(kind) else {
                continue;
            };
            // The columns whose height is still to find.
            let mut open = [0u64; 4];
            for (word, open) in open.iter_mut().enumerate() {
                for column in columns(word, changed[word]) {
                    if map.get(column as u32 & 15, column as u32 >> 4) as usize <= bottom + 16 {
                        *open |= 1 << (column & 63);
                    }
                }
            }
            for y in (0..16).rev() {
                if open == [0; 4] {
                    break;
                }
                let layer = &write.new[y << 8..][..256];
                for (word, open) in open.iter_mut().enumerate() {
                    for column in columns(word, *open) {
                        if kind.matches(facts::block_flags(layer[column])) {
                            *open &= !(1 << (column & 63));
                            let height = (bottom + y + 1) as u32;
                            map.set(column as u32 & 15, column as u32 >> 4, height);
                        }
                    }
                }
            }
            // No block of the section counts: search below it where the highest one was in it.
            for (word, open) in open.into_iter().enumerate() {
                for column in columns(word, open) {
                    self.lower_heightmap(kind, column, bottom);
                }
            }
        }
    }

    /// Moves the height of `column` down to its highest matching block below `bottom` (blocks
    /// above the chunk's lowest) if it is higher.
    fn lower_heightmap(&mut self, kind: HeightmapKind, column: usize, bottom: usize) {
        let (x, z) = (column as u32 & 15, column as u32 >> 4);
        let min_y = self.min_y();
        if self
            .heightmaps
            .get(kind)
            .is_none_or(|map| map.get(x, z) as usize <= bottom)
        {
            return;
        }
        let height = self
            .highest_matching(kind, x, z, min_y + jcast::len(bottom) - 1)
            .map_or(0, |found| (found + 1 - min_y).cast_unsigned());
        if let Some(map) = self.heightmaps.get_mut(kind) {
            map.set(x, z, height);
        }
    }
}

/// Local x, y and z of an entry.
#[inline]
fn local(entry: usize) -> (u32, u32, u32) {
    let axis = |shift: usize| (entry >> shift & 15) as u32;
    (axis(0), axis(8), axis(4))
}

/// The columns (`x + z * 16`) of the bits set in word `word` of a layer.
#[inline]
fn columns(word: usize, mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let column = (bits != 0).then(|| word << 6 | bits.trailing_zeros() as usize);
        bits &= bits.wrapping_sub(1);
        column
    })
}

#[cfg(test)]
mod tests;
