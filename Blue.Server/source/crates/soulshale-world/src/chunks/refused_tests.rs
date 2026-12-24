//! A stored chunk from before 1.20 that is not upgraded inside a newer world: it is refused,
//! never generated again and never saved over its record. So is one with stored entities but no
//! terrain; one with only POI is generated.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use soulshale_base::ChunkPos;
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::slots::{ChunkCodec, ChunkStatus, RecordMeta, TooOldRecord, WorldInfo};
use soulshale_nbt::{Compound, List, Tag};
use soulshale_storage::region::RegionFile;
use soulshale_storage::{
    AnvilCodec, Compression, IoPool, KeepUnreadable, OldChunks, RegionStore, StoreSettings,
    WorldFormat,
};

use super::step_tests::{Blank, NoLight};
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, FULL_LEVEL, InlineExecutor};

/// A 1.19.4 chunk (data version 3337) with `block` in it: a region record.
fn old_record(block: &str) -> Vec<u8> {
    let mut root = Compound::new();
    root.insert("DataVersion", 3337_i32);
    root.insert("xPos", 0_i32);
    root.insert("yPos", 0_i32);
    root.insert("zPos", 0_i32);
    root.insert("Status", "minecraft:full");
    root.insert("InhabitedTime", 1234_i64);
    let palette = List(vec![Tag::Compound(Compound::new().with("Name", block))]);
    let section = Compound::new()
        .with("Y", 0_i32)
        .with("block_states", Compound::new().with("palette", palette));
    root.insert("sections", List(vec![Tag::Compound(section)]));
    let mut nbt = Vec::new();
    soulshale_nbt::write::write_named("", &root, &mut nbt).expect("nbt");
    let mut record = vec![Compression::Deflate.id()];
    record.extend(Compression::Deflate.compress(&nbt).expect("deflate"));
    record
}

#[test]
fn chunks_older_than_1_20_are_never_generated_or_saved() {
    refused("minecraft:stone", OldChunks::default());
}

#[test]
fn old_chunks_with_blocks_of_a_mod_are_never_generated_or_saved() {
    refused("mod:ore", OldChunks::upgraded([]));
}

fn refused(block: &str, old_chunks: OldChunks) {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let dir = std::env::temp_dir().join(format!(
        "soulshale-refused-{}-{}",
        std::process::id(),
        block.replace(':', "-")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("region")).expect("dir");
    let pos = ChunkPos::new(0, 0);
    let file = dir.join("region/r.0.0.mca");
    let record = old_record(block);
    let mut region = RegionFile::open(&file, true).expect("open").expect("file");
    region.write_record(pos, &record).expect("write");
    region.sync().expect("sync");
    drop(region);

    let info = blank_world(&dir);
    let codec = Arc::new(KeepUnreadable::new(
        AnvilCodec::new(&info, Compression::Deflate).with_old_chunks(old_chunks),
        dir.join("unreadable"),
    ));
    // The codec names the refused record.
    let error = codec
        .decode(pos, &RecordMeta::default(), &record)
        .expect_err("refused");
    assert_eq!(
        TooOldRecord::of(&error).map(|old| old.data_version),
        Some(3337),
        "{error}"
    );

    let (mut chunks, io) = world_in(info, codec);
    let ticket = chunks.add_ticket(pos, FULL_LEVEL);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !chunks.blocked_by_refusal(pos) {
        assert!(Instant::now() < deadline, "the old chunk was not refused");
        chunks.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    // A neighbouring ticket needs the refused chunk. An independent one must still finish.
    let neighbour = ChunkPos::new(1, 0);
    let far = ChunkPos::new(40, 0);
    let nearby_ticket = chunks.add_ticket(neighbour, FULL_LEVEL);
    let far_ticket = chunks.add_ticket(far, FULL_LEVEL);
    loop {
        chunks.prepare_tick();
        if chunks.pending_full() == 0 {
            break;
        }
        assert!(Instant::now() < deadline, "saved tickets stalled");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(chunks.blocked_by_refusal(neighbour));
    assert!(!chunks.blocked_by_refusal(far));
    assert!(chunks.is_loaded_full(far));
    assert!(!chunks.is_loaded_full(neighbour));
    chunks.remove_ticket(nearby_ticket);
    chunks.remove_ticket(far_ticket);
    for _ in 0..50 {
        chunks.tick();
    }
    // It takes no step: not generated, not full.
    let status = chunks.system.as_ref().and_then(|s| s.status(pos));
    assert_eq!(status, Some(ChunkStatus::Empty));
    assert!(!chunks.is_loaded_full(pos));

    // Even marked changed, neither a save round nor its unload writes it.
    let holder = chunks
        .system
        .as_mut()
        .and_then(|s| s.protos.get_mut(&pos))
        .expect("holder");
    holder.saved.dirty = true;
    holder.saved.entities_dirty = true;
    holder.saved.poi_dirty = true;
    chunks.changed.push(pos);
    chunks.save_all(true);
    chunks.remove_ticket(ticket);
    let deadline = Instant::now() + Duration::from_secs(20);
    while chunks
        .system
        .as_ref()
        .is_some_and(|s| s.protos.contains_key(&pos))
    {
        assert!(
            Instant::now() < deadline,
            "the refused chunk did not unload"
        );
        chunks.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!chunks.blocked_by_refusal(pos));
    chunks.save_all(true);
    drop(chunks);
    io.shutdown();

    // The chunks around it were generated and saved; its own record is the same.
    let region = RegionFile::open(&file, false).expect("open").expect("file");
    assert_eq!(region.read_record(pos).expect("record"), Some(record));
    assert!(
        !dir.join("unreadable").exists(),
        "a refused record is no unreadable one"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Vanilla writes POI of chunks at the edge of its generation whose terrain it never saves.
#[test]
fn a_chunk_with_only_poi_is_generated_and_one_with_entities_is_refused() {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let dir = std::env::temp_dir().join(format!("soulshale-only-poi-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (only_poi, with_entities) = (ChunkPos::new(0, 0), ChunkPos::new(20, 0));
    let info = blank_world(&dir);
    let codec = Arc::new(AnvilCodec::new(&info, Compression::Deflate));
    let mut chunk = ProtoChunk::empty(only_poi, &info);
    let mut poi = Vec::new();
    let sections = Compound::new().with("Sections", Compound::new());
    soulshale_nbt::write::write_stored_compound(&sections, &mut poi).expect("nbt");
    chunk.poi = Some(poi.into());
    let poi = codec.encode_poi(&chunk).expect("poi").1;
    let entities = codec
        .encode_entities(&ProtoChunk::empty(with_entities, &info))
        .expect("entities")
        .1;
    for (folder, pos, record) in [
        ("poi", only_poi, poi),
        ("entities", with_entities, entities),
    ] {
        std::fs::create_dir_all(dir.join(folder)).expect("dir");
        let file = dir.join(folder).join("r.0.0.mca");
        let mut region = RegionFile::open(&file, true).expect("open").expect("file");
        region.write_record(pos, &record).expect("write");
        region.sync().expect("sync");
    }
    let (mut chunks, io) = world_in(info, codec);
    chunks.add_ticket(only_poi, FULL_LEVEL);
    chunks.add_ticket(with_entities, FULL_LEVEL);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !chunks.is_loaded_full(only_poi) || !chunks.blocked_by_refusal(with_entities) {
        assert!(Instant::now() < deadline, "not generated or not refused");
        chunks.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!chunks.blocked_by_refusal(only_poi));
    let stored = chunks.chunk(only_poi).expect("chunk").poi.is_some();
    assert!(stored, "the stored POI go to the game");
    drop(chunks);
    io.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

fn blank_world(dir: &Path) -> WorldInfo {
    WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: dir.to_owned(),
        min_y: 0,
        height: 16,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    }
}

fn world_in(info: WorldInfo, codec: Arc<dyn ChunkCodec>) -> (Chunks, IoPool) {
    let io = IoPool::new(1).expect("io pool");
    let store = RegionStore::new(
        info.dir.clone(),
        WorldFormat::Anvil,
        StoreSettings {
            sync: false,
            ..StoreSettings::default()
        },
        io.clone(),
    );
    let slots = ChunkSlots {
        store: Arc::new(store),
        codec,
        generator: Arc::new(Blank(info.clone())),
        light: Arc::new(NoLight),
        executor: Arc::new(InlineExecutor),
    };
    (Chunks::new(info, ChunkSettings::default(), slots), io)
}
