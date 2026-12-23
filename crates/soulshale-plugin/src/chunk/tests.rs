//! The records of a chunk call, with a stand-in for the host's function.

use super::*;

const STONE: BlockState = BlockState(1);
const DIRT: BlockState = BlockState(10);

/// What the host sees of a section: its Y and the lengths of palette, indices and biomes.
type Lens = (i32, usize, usize, usize);

/// Answers a read as the host does, writing to every array of every section: the states 1 and
/// 10, index 1 at block 7, biome 3, and `palette_len` as the length of the palette.
fn answer(data: &mut ChunkData, palette_len: u32) -> Vec<Lens> {
    let mut lens = Vec::new();
    // SAFETY: the records and their arrays are valid for the call.
    unsafe {
        for s in data.sections.as_mut_slice() {
            assert_eq!(s.size, abi::size_of::<Record>());
            lens.push((s.y, s.palette.len, s.indices.len, s.biomes.len));
            let palette = s.palette.as_mut_slice();
            palette.fill(99);
            palette[..2].copy_from_slice(&[1, 10]);
            let indices = s.indices.as_mut_slice();
            indices.fill(0);
            indices[7] = 1;
            s.biomes.as_mut_slice().fill(3);
            s.palette_len = palette_len;
        }
    }
    lens
}

/// Reads through [`answer`]; what the host saw.
fn read(out: &mut ChunkSections, ys: impl IntoIterator<Item = i32>, read: ChunkRead) -> Vec<Lens> {
    let mut lens = Vec::new();
    out.read((1, 2), ys, read, |data| {
        lens = answer(data, 2);
        Ok(())
    })
    .unwrap();
    lens
}

fn ys(sections: &ChunkSections) -> Vec<i32> {
    sections.iter().map(ChunkSection::y).collect()
}

#[test]
fn a_buffer_is_shared_between_threads() {
    fn check<T: Send + Sync>() {}
    check::<ChunkSections>();
}

#[test]
fn a_read_fills_the_buffer_and_reuses_it() {
    let mut out = ChunkSections::new();
    let lens = read(
        &mut out,
        -4..=19,
        ChunkRead::new().biomes(BiomeDetail::Blocks),
    );
    assert_eq!(lens.len(), 24);
    assert!(lens.iter().all(|l| (l.1, l.2, l.3) == (4096, 4096, 4096)));
    let section = out.get(19).unwrap();
    assert_eq!(section.palette(), [STONE, DIRT]);
    assert_eq!(section.block(7), Some(DIRT));
    assert_eq!(section.block(8), Some(STONE));
    assert_eq!(section.block(4096), None);
    assert!(matches!(section.biomes(), Some(Biomes::Blocks(b)) if b[4095] == 3));

    // A smaller read of other sections shows nothing of the one before.
    let lens = read(&mut out, [5], ChunkRead::new());
    assert_eq!(lens, [(5, 4096, 4096, 0)]);
    assert_eq!(ys(&out), [5]);
    assert_eq!(out.get(5).unwrap().biomes(), None);
    assert!(out.get(-4).is_none());
    let lens = read(&mut out, [5], ChunkRead::new().biomes(BiomeDetail::Cells));
    assert_eq!(lens, [(5, 4096, 4096, 64)]);
    assert!(matches!(out.get(5).unwrap().biomes(), Some(Biomes::Cells(b)) if b[63] == 3));
}

/// Two records over one buffer would be two `&mut` to it in the host.
#[test]
fn a_section_named_twice_is_read_once() {
    let mut out = ChunkSections::new();
    let lens = read(&mut out, [0, 0, 3, 0, 3], ChunkRead::new());
    assert_eq!(lens, [(0, 4096, 4096, 0), (3, 4096, 4096, 0)]);
    assert_eq!(ys(&out), [0, 3]);
    assert_eq!(out.section(0).y(), 0);
    assert_eq!(
        out.iter().count(),
        2,
        "a section that is there is not added"
    );
}

#[test]
fn more_sections_than_a_world_has_are_refused_before_the_call() {
    let mut out = ChunkSections::new();
    let lens = read(&mut out, (0..254).chain(0..254), ChunkRead::new());
    assert_eq!(lens.len(), 254);
    let refused = out.read((0, 0), 0..i32::MAX, ChunkRead::new(), |_| {
        unreachable!("the host is not called")
    });
    assert_eq!(refused.unwrap_err().code(), ErrorCode::InvalidArgument);
    assert_eq!(out.iter().count(), 0);
}

#[test]
fn a_failed_read_leaves_an_empty_buffer() {
    let mut out = ChunkSections::new();
    read(&mut out, 0..4, ChunkRead::new());
    out.set_block_entities_nbt(&[10, 0, 0, 0]);
    let failed = out.read((0, 0), 0..4, ChunkRead::new().block_entities(), |data| {
        answer(data, 2);
        Err(ErrorCode::NotLoaded.into())
    });
    assert_eq!(failed.unwrap_err().code(), ErrorCode::NotLoaded);
    assert_eq!(out.iter().count(), 0);
    assert_eq!(out.block_entities_nbt(), []);
}

#[test]
fn a_palette_length_beyond_the_room_is_capped() {
    let mut out = ChunkSections::new();
    out.read((0, 0), [0], ChunkRead::new(), |data| {
        answer(data, u32::MAX);
        Ok(())
    })
    .unwrap();
    assert_eq!(out.get(0).unwrap().palette().len(), SECTION_BLOCKS);
}

#[test]
fn options_become_flags() {
    let mut out = ChunkSections::new();
    let mut seen = |options: ChunkRead| {
        let mut seen = None;
        out.read((1, 2), [0], options, |data| {
            let sink = !data.block_entities_out.is_null();
            seen = Some((data.x, data.z, data.flags, sink));
            Ok(())
        })
        .unwrap();
        seen.unwrap()
    };
    assert_eq!(seen(ChunkRead::new()), (1, 2, 0, false));
    assert_eq!(
        seen(ChunkRead::new().load().block_entities()),
        (1, 2, batch_flag::LOAD, true)
    );
    let mut flags = |options: ChunkWrite<'_>| {
        let mut flags = None;
        out.write((1, 2), options, |data| {
            flags = Some(data.flags);
            Ok(())
        })
        .unwrap();
        flags.unwrap()
    };
    assert_eq!(flags(ChunkWrite::new()), 0);
    assert_eq!(flags(ChunkWrite::new().load()), batch_flag::LOAD);
    assert_eq!(flags(ChunkWrite::new().updates()), batch_flag::UPDATE);
    assert_eq!(
        flags(ChunkWrite::new().replace_block_entities()),
        batch_flag::REPLACE_BLOCK_ENTITIES
    );
}

/// More sections than the records on the stack, each with what it has.
#[test]
fn a_write_passes_what_the_sections_have_and_keeps_it() {
    let mut all = ChunkSections::new();
    for y in 0..40 {
        all.section(y).fill(STONE);
    }
    all.section(0).palette_index(DIRT).unwrap();
    all.section(40).set_biomes(Biomes::Cells(&[KEEP_BIOME; 64]));
    all.section(41);
    all.set_block_entities_nbt(&[10, 0, 0, 0]);
    for _ in 0..2 {
        let changed = all.write((0, 0), ChunkWrite::new(), |data| {
            // SAFETY: the records and bytes are valid for the call.
            let (sections, nbt) = unsafe {
                (
                    data.sections.as_mut_slice(),
                    data.block_entities_in.as_slice(),
                )
            };
            assert_eq!(nbt, [10, 0, 0, 0]);
            let lens: Vec<Lens> = sections
                .iter()
                .map(|s| (s.y, s.palette.len, s.indices.len, s.biomes.len))
                .collect();
            assert_eq!(lens.len(), 42);
            assert_eq!(lens[0], (0, 2, 4096, 0));
            assert_eq!(lens[39], (39, 1, 4096, 0));
            assert_eq!(lens[40..], [(40, 0, 0, 64), (41, 0, 0, 0)]);
            data.changed = 5;
            Ok(())
        });
        assert_eq!(changed.unwrap(), 5);
        assert_eq!(all.get(0).unwrap().palette(), [STONE, DIRT]);
    }
}

#[test]
fn blocks_are_filled_and_set() {
    let mut out = ChunkSections::new();
    read(&mut out, [0], ChunkRead::new());
    let section = out.section(0);
    section.fill(BlockState::NONE);
    assert_eq!(section.palette(), [BlockState::NONE]);
    assert_eq!(section.block(7), Some(BlockState::NONE), "no index is left");
    let index = section.palette_index(STONE).unwrap();
    assert_eq!(section.palette_index(STONE).unwrap(), index);
    let at = ChunkSection::index(-1, 17, 2);
    assert_eq!(at, (16 + 2) * 16 + 15);
    section.indices_mut().unwrap()[at] = index;
    assert_eq!(section.block(at), Some(STONE));
    section.fill(DIRT);
    assert_eq!(section.block(at), Some(DIRT), "changed indices are reset");

    let indices = [0; SECTION_BLOCKS];
    let full: Vec<BlockState> = (0..4096).map(BlockState).collect();
    section.set_blocks(&full, &indices).unwrap();
    assert_eq!(section.palette_index(BlockState(4095)).unwrap(), 4095);
    let beyond = section.palette_index(BlockState(4096)).unwrap_err();
    assert_eq!(beyond.code(), ErrorCode::Limit);
    let long = vec![STONE; 4097];
    for bad in [&[], long.as_slice()] {
        let refused = section.set_blocks(bad, &indices).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::InvalidArgument);
    }
    assert_eq!(
        section.palette().len(),
        4096,
        "a refused palette changes nothing"
    );

    let new = out.section(1);
    assert!(new.indices().is_none() && new.indices_mut().is_none());
}

#[test]
fn block_entities_survive_a_round_trip() {
    let mut out = ChunkSections::new();
    assert_eq!(out.block_entities().unwrap().len(), 0);
    out.set_block_entities(vec![Compound::new().with("x", Nbt::Int(1))]);
    let nbt = out.block_entities_nbt().to_vec();
    out.read((0, 0), [0], ChunkRead::new().block_entities(), |data| {
        // SAFETY: the sink is valid for the call; the host may write in parts.
        unsafe {
            let sink = &*data.block_entities_out;
            for part in nbt.chunks(3) {
                (sink.write)(sink.state, Bytes::new(part));
            }
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(out.block_entities_nbt(), nbt);
    let entities = out.block_entities().unwrap();
    assert_eq!(entities[0].get("x").and_then(Nbt::as_i64), Some(1));
    out.set_block_entities_nbt(&[1, 2]);
    assert!(out.block_entities().is_err());
}
