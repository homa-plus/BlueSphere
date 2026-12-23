//! The boxes of dense changes: which box is reset, and how its light goes on out of it.

use soulshale_base::{BlockPos, ChunkPos, Direction, jcast};
use soulshale_chunk::light::LightNibbles;

use super::{ALL_DIRECTIONS, Border, FIXED, Frame, Kind, Queue, Region, Update};
use crate::facts::LightFacts;

impl<'a> Update<'a> {
    /// The box the light of a chunk's `changes` can reach, if they are dense: at most `limit`
    /// cells of it per change.
    pub(super) fn dense(
        &self,
        pos: ChunkPos,
        changes: &[BlockPos],
        switches: &[[i32; 4]],
        limit: i64,
    ) -> Option<Region> {
        let changed = i64::from(jcast::len(changes.len()));
        // The smallest box of a chunk's changes.
        if changed.saturating_mul(limit) < 44 * 44 * 29 {
            return None;
        }
        let cells = changes.iter().map(|change| change.y - self.min_y);
        let (mut low, mut high) = (cells.clone().min()?, cells.max()?);
        for &[x, z, old, new] in switches {
            if (x >> 4, z >> 4) == (pos.x, pos.z) {
                low = low.min(old.min(new));
                high = high.max(old.max(new) - 1);
            }
        }
        let region = Region {
            min: [pos.x * 16 - 14, (low - 14).max(-16), pos.z * 16 - 14],
            max: [
                pos.x * 16 + 15 + 14,
                (high + 14).min(self.height + 15),
                pos.z * 16 + 15 + 14,
            ],
        };
        (region.volume() <= changed.saturating_mul(limit)).then_some(region)
    }

    /// The lowest cell full sky light may have reached through one of a chunk's `changes` (sorted
    /// by column, then y) before or after them, whatever the changed blocks were.
    pub(super) fn lowest_reach(&self, changes: &[BlockPos]) -> i32 {
        let mut lowest = self.height;
        for column in changes.chunk_by(|a, b| (a.x, a.z) == (b.x, b.z)) {
            let Some(chunk) = self.chunk(column[0].chunk()) else {
                continue;
            };
            let (x, z) = (column[0].x & 15, column[0].z & 15);
            let mut y = column[0].y - self.min_y;
            while y > 0 {
                let section = (y - 1) >> 4;
                let blocks = chunk.chunk.section_blocks(jcast::index(section));
                if blocks.is_empty() {
                    y = section * 16;
                    continue;
                }
                let state = blocks.block(
                    x.cast_unsigned(),
                    ((y - 1) & 15).cast_unsigned(),
                    z.cast_unsigned(),
                );
                if LightFacts::light(state).1 > 0 {
                    break;
                }
                y -= 1;
            }
            // Below the bottom block it goes on below the world.
            lowest = lowest.min(if y == 0 { -16 } else { y });
        }
        lowest
    }

    /// Whether a box of dense changes holds block light, before or after them: any stored in the
    /// chunks it reaches or emitted there.
    pub(super) fn block_light_near(&self, region: &Region) -> bool {
        let sections =
            (region.min[1] >> 4).max(0)..=(region.max[1] >> 4).min((self.height >> 4) - 1);
        let mut states = [0u16; 4096];
        (region.min[2] >> 4..=region.max[2] >> 4).any(|cz| {
            (region.min[0] >> 4..=region.max[0] >> 4).any(|cx| {
                self.chunk(ChunkPos::new(cx, cz)).is_some_and(|chunk| {
                    self.light_of(chunk).block().iter().any(|layer| {
                        !matches!(layer, LightNibbles::Absent | LightNibbles::Uniform(0))
                    }) || sections.clone().any(|section| {
                        let blocks = chunk.chunk.section_blocks(jcast::index(section));
                        !blocks.is_empty() && {
                            blocks.copy_to(&mut states);
                            states.iter().any(|&state| LightFacts::light(state).0 > 0)
                        }
                    })
                })
            })
        })
    }

    /// The light goes on out of the recomputed boxes: after their cells and all other seeds
    /// have their levels.
    pub(super) fn seed_border(&mut self, queue: &mut Queue<'a>, border: &[Border]) {
        for &(cell, old, directions) in border {
            let Some((slot, index)) = queue.at(self, cell) else {
                continue;
            };
            let new = queue.level(slot, index);
            if new > old {
                queue.increase[usize::from(new)].push((cell, directions, false));
            } else if new < old && old > 1 {
                // A cell outside that this one lit may have lit it in return.
                queue.set(slot, index, 0);
                queue.decrease.push((cell, old, ALL_DIRECTIONS));
                if queue.kind == Kind::Block {
                    let emission = LightFacts::light(queue.state(slot, index)).0;
                    if emission > 0 {
                        queue.increase[usize::from(emission)].push((cell, ALL_DIRECTIONS, true));
                    }
                }
            }
        }
    }

    /// Adds the cells at the border of a recomputed box whose level changed.
    pub(super) fn note_border(
        region: &Region,
        frame: Frame,
        new: &[u8],
        old: &[u8],
        border: &mut Vec<Border>,
    ) {
        let Frame { origin, size } = frame;
        for dir in Direction::ALL {
            let normal = dir.normal();
            let (mut min, mut max) = (region.min, region.max);
            for axis in 0..3 {
                match normal[axis] {
                    1 => min[axis] = max[axis],
                    -1 => max[axis] = min[axis],
                    _ => {}
                }
            }
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    for x in min[0]..=max[0] {
                        let [bx, by, bz] =
                            [x - origin[0], y - origin[1], z - origin[2]].map(jcast::index);
                        let index = (by * size[2] + bz) * size[0] + bx;
                        // Fixed cells (no chunk or no light there) did not change.
                        if new[index] & FIXED == 0 && new[index] != old[index] {
                            border.push(([x, y, z], old[index], 1 << dir as u8));
                        }
                    }
                }
            }
        }
    }
}
