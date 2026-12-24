use super::*;
use crate::ContainerData;
use crate::dense::DensePool;
use crate::light::ChunkLight;
use crate::test_support::{self, AIR, CAVE_AIR, FLOWER, LEAVES, STONE, TICKING, WATER};

/// Lowest block Y of the chunks.
const MIN_Y: i32 = -64;

/// Xorshift.
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % bound
    }
}

/// An empty chunk of four sections, paletted and dense.
fn empty_chunks() -> [Chunk; 2] {
    let empty = Chunk::new(MIN_Y, 64, 0, AIR);
    let dense = DensePool::new(4)
        .from_columns(&vec![AIR; 256 * 64], 64, |_| true)
        .expect("dense blocks");
    let dense = Chunk::from_dense(
        MIN_Y >> 4,
        empty.sections().to_vec(),
        dense,
        ChunkLight::new(4),
        Default::default(),
    );
    [empty, dense]
}

/// `set_block` on every block of a section; the number that changed.
fn single_writes(chunk: &mut Chunk, index: usize, new: &[Option<u16>]) -> usize {
    let bottom = MIN_Y + jcast::len(index * 16);
    (0..4096)
        .filter(|&entry| {
            let (x, y, z) = local(entry);
            new[entry].is_some_and(|state| {
                chunk
                    .set_block(x, bottom + y.cast_signed(), z, state)
                    .is_some()
            })
        })
        .count()
}

fn values(chunk: &Chunk, index: usize) -> [u16; 4096] {
    let mut out = [0; 4096];
    chunk.section_blocks(index).copy_to(&mut out);
    out
}

/// Blocks, summaries, the caches of the sections and the heightmaps, not the palettes.
fn assert_same(actual: &Chunk, expected: &Chunk) {
    for index in 0..expected.section_count() {
        assert!(
            values(actual, index) == values(expected, index),
            "blocks of {index}"
        );
        if let (Some(actual), Some(expected)) = (&actual.dense, &expected.dense) {
            assert_eq!(actual.non_air(index), expected.non_air(index));
        } else {
            let (actual, expected) = (&actual.sections()[index], &expected.sections()[index]);
            assert_eq!(actual.summary(), expected.summary());
            assert_eq!(actual.biomes(), expected.biomes());
        }
        assert_eq!(
            actual.section_all_conductors(index),
            expected.section_all_conductors(index)
        );
    }
    assert_eq!(actual.top_non_air_section(), expected.top_non_air_section());
    assert_eq!(
        actual.next_randomly_ticking(0),
        expected.next_randomly_ticking(0)
    );
    assert_eq!(actual.heightmaps(), expected.heightmaps());
    let known = |chunk: &Chunk| {
        chunk.sky_sources().get().map(|values| {
            values
                .each_ref()
                .map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
        })
    };
    assert_eq!(known(actual), known(expected));
}

/// Writes `new` both ways into copies of `start` and compares; the bulk result.
fn check(start: &Chunk, index: usize, new: &[Option<u16>]) -> Chunk {
    let (mut expected, mut actual) = (start.clone(), start.clone());
    let mut write = SectionWrite::default();
    let count = actual.compare_section(index, |entry| new[entry], &mut write);
    assert_eq!(count, single_writes(&mut expected, index, new));
    assert_eq!(count, write.changed().count());
    for (entry, old, state) in write.changes() {
        assert_eq!(old, values(start, index)[entry]);
        assert_eq!(state, values(&expected, index)[entry]);
    }
    actual.apply_section(&write);
    assert_same(&actual, &expected);

    // Without the heightmaps, as chunk generators write.
    let mut generated = start.clone();
    assert_eq!(
        generated.write_section_blocks(index, |entry| new[entry]),
        count > 0
    );
    generated.prime_live_heightmaps();
    assert_same(&generated, &expected);
    actual
}

#[test]
fn matches_single_writes_on_random_sections() {
    test_support::install();
    let states = [AIR, STONE, WATER, LEAVES, FLOWER, TICKING, AIR, CAVE_AIR];
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for mut chunk in empty_chunks() {
        for round in 0..60 {
            // From a few blocks to all, of one state to all, in runs of whole layers or mixed.
            let share = [1, 60, 500, 1000, 1000][rng.below(5)];
            let kinds = 1 + rng.below(states.len());
            let from = rng.below(states.len());
            let layers = rng.below(2) == 0;
            let new: Vec<Option<u16>> = (0..4096)
                .map(|entry| {
                    let pick = if layers { entry >> 8 } else { rng.below(997) };
                    (rng.below(1000) < share).then_some(states[(from + pick % kinds) % 8])
                })
                .collect();
            for (column, value) in chunk.sky_sources.get_or_init().iter().enumerate() {
                value.store((column % 70) as u16, std::sync::atomic::Ordering::Relaxed);
            }
            // The lowest and the highest section too.
            chunk = check(&chunk, round % 4, &new);
        }
    }
}

#[test]
fn air_into_a_section_of_only_air_is_no_change() {
    test_support::install();
    for mut chunk in empty_chunks() {
        let mut write = SectionWrite::default();
        assert_eq!(chunk.compare_section(1, |_| Some(CAVE_AIR), &mut write), 0);
        // Removing the only block makes the rest of the write air into air.
        chunk.set_block(0, MIN_Y + 16, 0, STONE);
        let mut new = [Some(CAVE_AIR); 4096];
        new[0] = Some(AIR);
        assert_eq!(chunk.compare_section(1, |i| new[i], &mut write), 1);
        let written = check(&chunk, 1, &new);
        assert_eq!(written.block(1, MIN_Y + 16, 0), Some(AIR));
        // With a block that stays every air variant counts.
        new[0] = None;
        assert_eq!(chunk.compare_section(1, |i| new[i], &mut write), 4095);
        check(&chunk, 1, &new);
    }
}

#[test]
fn builds_the_smallest_container() {
    test_support::install();
    let chunk = {
        // Entries no block uses any more.
        let mut chunk = Chunk::new(MIN_Y, 64, 7, AIR);
        for state in 100..140 {
            chunk.set_block(3, MIN_Y + 3, 3, state);
        }
        chunk
    };
    for (states, bits) in [(1, 0), (2, 4), (16, 4), (17, 5), (256, 8), (257, 16)] {
        let new: Vec<_> = (0..4096).map(|entry| Some(1 + entry % states)).collect();
        for index in [0, 3] {
            let written = check(&chunk, index, &new);
            let section = &written.sections()[index];
            assert_eq!(section.blocks().bits(), bits, "{states} states");
            assert_eq!(section.biome(1, 2, 3), 7);
            if let ContainerData::Indirect { palette, .. } = section.blocks().data() {
                assert_eq!(palette.len(), usize::from(states));
            }
        }
    }
}

#[test]
fn snapshots_keep_their_blocks() {
    test_support::install();
    let mut chunk = Chunk::new(MIN_Y, 64, 0, AIR);
    chunk.set_block(1, MIN_Y, 1, STONE);
    let snapshot = chunk.clone();
    let mut write = SectionWrite::default();
    chunk.compare_section(0, |_| Some(WATER), &mut write);
    chunk.apply_section(&write);
    assert_eq!(snapshot.block(1, MIN_Y, 1), Some(STONE));
    assert_eq!(snapshot.block(0, MIN_Y, 0), Some(AIR));
    assert_eq!(chunk.block(1, MIN_Y, 1), Some(WATER));
}
