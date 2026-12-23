//! The world's coordinate limits, checked in one place for every plugin call: blocks from
//! -30,000,000 to 29,999,999 (Vanilla's `Level.isInWorldBounds`) and the chunks that hold them.

use std::ops::Range;

use soulshale_abi::BlockPos;
use soulshale_plugin_host::api::{Error, Result};

/// The block X and Z inside the world.
const BLOCKS: Range<i32> = -30_000_000..30_000_000;

/// The chunks of [`BLOCKS`], as `/forceload` takes them.
const CHUNKS: Range<i32> = BLOCKS.start >> 4..BLOCKS.end >> 4;

/// How far the world's edges are from 0.
const EDGE: f64 = 3.0e7;

/// Whether chunk coordinates are inside the world's coordinate limits.
pub(super) fn valid_chunk(x: i32, z: i32) -> Result<()> {
    if CHUNKS.contains(&x) && CHUNKS.contains(&z) {
        Ok(())
    } else {
        Err(Error::invalid("the chunk is outside the world"))
    }
}

/// Whether a block's X and Z are inside the world's coordinate limits (its Y is not checked:
/// the build height is the world's).
pub(super) fn valid_block(pos: BlockPos) -> Result<()> {
    if BLOCKS.contains(&pos.x) && BLOCKS.contains(&pos.z) {
        Ok(())
    } else {
        Err(Error::invalid("the position is outside the world"))
    }
}

/// Whether a position is finite and in a block inside the world's coordinate limits. Its Y
/// may be as far from 0.
#[must_use]
pub fn valid_position([x, y, z]: [f64; 3]) -> bool {
    (-EDGE..EDGE).contains(&x) && (-EDGE..EDGE).contains(&z) && y.abs() < EDGE
}

/// Whether a box is finite and inside the world's coordinate limits: its corners may lie on
/// the world's edges.
pub(super) fn valid_corners(corners: &[f64; 6]) -> bool {
    corners.iter().all(|c| c.abs() <= EDGE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_abi::status;

    /// The first and last chunk of the world are valid, those beyond and the integer limits not.
    #[test]
    fn valid_chunks_are_those_of_the_world() {
        for c in [-1_875_000, 0, 1_874_999] {
            assert!(
                valid_chunk(c, 0).is_ok() && valid_chunk(0, c).is_ok(),
                "{c}"
            );
        }
        for c in [i32::MIN, -1_875_001, 1_875_000, i32::MAX] {
            for (x, z) in [(c, 0), (0, c)] {
                let refused = valid_chunk(x, z).map_err(|e| e.code);
                assert_eq!(refused, Err(status::INVALID_ARGUMENT), "{x} {z}");
            }
        }
    }

    /// The same for blocks, at any height.
    #[test]
    fn valid_blocks_are_those_of_the_world() {
        for c in [-30_000_000, 0, 29_999_999] {
            for (x, z) in [(c, 0), (0, c)] {
                assert!(valid_block(BlockPos { x, y: i32::MIN, z }).is_ok(), "{c}");
            }
        }
        for c in [i32::MIN, -30_000_001, 30_000_000, i32::MAX] {
            for (x, z) in [(c, 0), (0, c)] {
                let refused = valid_block(BlockPos { x, y: 0, z }).map_err(|e| e.code);
                assert_eq!(refused, Err(status::INVALID_ARGUMENT), "{x} {z}");
            }
        }
    }

    /// A position is valid where its block is; a box may reach both edges.
    #[test]
    fn valid_positions_are_in_the_blocks_of_the_world() {
        for c in [-3.0e7, 0.0, 29_999_999.99] {
            assert!(valid_position([c, 0.0, 0.0]) && valid_position([0.0, 0.0, c]));
        }
        for c in [-30_000_000.01, 3.0e7, f64::NAN, f64::INFINITY] {
            assert!(!valid_position([c, 0.0, 0.0]) && !valid_position([0.0, 0.0, c]));
            assert!(!valid_position([0.0, c, 0.0]));
        }
        assert!(valid_corners(&[-3.0e7, 0.0, -3.0e7, 3.0e7, 0.0, 3.0e7]));
        for c in [-30_000_000.01, 30_000_000.01, f64::NAN, f64::INFINITY] {
            assert!(!valid_corners(&[0.0, 0.0, 0.0, 0.0, 0.0, c]));
        }
    }
}
