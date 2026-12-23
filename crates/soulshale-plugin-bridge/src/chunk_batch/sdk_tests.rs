//! The SDK's chunk calls (`soulshale_plugin::chunk`) against a loaded level: a plugin reads,
//! changes and writes sections through the C ABI in a task of its world.

use std::process::Command;

use soulshale_abi::WorldHandle;
use soulshale_abi::chunks::ChunkData;
use soulshale_data::block::BlockId;
use soulshale_game::level::Level;
use soulshale_plugin::chunk::{
    BiomeDetail, Biomes, ChunkRead, ChunkSection, ChunkSections, ChunkWrite, KEEP_BIOME,
};
use soulshale_plugin::nbt::{Compound, Nbt};
use soulshale_plugin::prelude::{ConcurrentPlugin, Load, Owner, Result};
use soulshale_plugin::{BlockState, Concurrent, Ctx, ErrorCode, World, scheduler};
use soulshale_plugin_host::api::{self, Owned, Subject, chunks as host_chunks};
use soulshale_plugin_host::{NoWorlds, PluginHost};

use super::{chunk, read_sections, write_sections};
use crate::test_level::flat_level;

const WORLD: WorldHandle = WorldHandle {
    index: 0,
    generation: 1,
};
/// The chest, in chunk 0, 0 and section -4.
const CHEST: (i32, i32, i32) = (1, -56, 2);

/// A level lent whole to the plugin's task; it answers the chunk calls.
struct Whole(Level);

impl Owned for Whole {
    fn handle(&self) -> WorldHandle {
        WORLD
    }

    fn owns(&self, subject: &Subject) -> bool {
        matches!(*subject, Subject::World(w) if w.index == WORLD.index)
    }
}

impl api::ChunksWrite for Whole {
    fn read(&mut self, _: WorldHandle, data: &mut ChunkData) -> api::Result<()> {
        // SAFETY: the record comes from the plugin's call, its pointers valid for it.
        unsafe {
            host_chunks::read_batch(data, |read| {
                let pos = chunk(&mut self.0, read.x, read.z, read.load)?;
                Ok(read_sections(&self.0, pos, read)?)
            })
        }
    }

    fn write(&mut self, _: WorldHandle, data: &mut ChunkData) -> api::Result<()> {
        // SAFETY: as in `read`.
        unsafe {
            host_chunks::write_batch(data, |write| Ok(write_sections(&mut self.0, write, 2)?))
        }
    }
}

impl api::AdvancementsRead for Whole {}
impl api::AiRead for Whole {}
impl api::AiWrite for Whole {}
impl api::BlocksRead for Whole {}
impl api::BlocksWrite for Whole {}
impl api::BossBarsRead for Whole {}
impl api::BossBarsWrite for Whole {}
impl api::ChunksRead for Whole {}
impl api::CommandsWrite for Whole {}
impl api::EntitiesRead for Whole {}
impl api::EntitiesWrite for Whole {}
impl api::InventoriesRead for Whole {}
impl api::InventoriesWrite for Whole {}
impl api::MenuTargetsRead for Whole {}
impl api::MenuTargetsWrite for Whole {}
impl api::MenuStorageWrite for Whole {}
impl api::LootRead for Whole {}
impl api::PlayersRead for Whole {}
impl api::PlayersWrite for Whole {}
impl api::RaidsRead for Whole {}
impl api::RaidsWrite for Whole {}
impl api::FakePlayersWorld for Whole {}
impl api::RecipesRead for Whole {}
impl api::RecipesWrite for Whole {}
impl api::StructuresRead for Whole {}
impl api::StructuresWrite for Whole {}
impl api::WorldsRead for Whole {}
impl api::WorldsWrite for Whole {}

fn state(name: &str) -> BlockState {
    BlockState(u32::from(
        BlockId::by_name(name).expect("a block").default_state().0,
    ))
}

/// The plugin: its task on the world runs every check, a failed one ends the process.
struct Editor;

impl ConcurrentPlugin for Editor {
    fn load(_: &mut Load<Self, Concurrent>) -> Result<Self> {
        Ok(Editor)
    }

    fn enable(&self, _: &Ctx<'_>) -> Result<()> {
        scheduler::run_on(Owner::World(WORLD), 0, |ctx| {
            blocks(ctx)?;
            biomes(ctx)?;
            chest(ctx)?;
            refusals(ctx);
            println!("{DONE}");
            Ok(())
        })?;
        Ok(())
    }
}

/// A read, changed and written back: only what an index names changes.
fn blocks(ctx: &Ctx<'_>) -> Result<()> {
    let (world, bedrock, stone) = (
        ctx.world(WORLD),
        state("minecraft:bedrock"),
        state("minecraft:stone"),
    );
    let mut buf = ChunkSections::new();
    world.read_chunk(0, 0, [-4, -3, -4], ChunkRead::new(), &mut buf)?;
    assert_eq!(
        buf.iter().map(ChunkSection::y).collect::<Vec<_>>(),
        [-4, -3]
    );
    let section = buf.section(-4);
    assert_eq!(section.block(0), Some(bedrock));
    let above = section.block(ChunkSection::index(3, 1, 0));
    assert_eq!(world.write_chunk(0, 0, &mut buf, ChunkWrite::new())?, 0);

    let mut edit = ChunkSections::new();
    let section = edit.section(-4);
    section.fill(BlockState::NONE);
    let index = section.palette_index(stone)?;
    section.indices_mut().expect("filled")[3] = index;
    assert_eq!(world.write_chunk(0, 0, &mut edit, ChunkWrite::new())?, 1);
    world.read_chunk(0, 0, [-4], ChunkRead::new(), &mut edit)?;
    let section = edit.section(-4);
    assert_eq!(section.block(3), Some(stone));
    assert_eq!(section.block(2), Some(bedrock));
    assert_eq!(section.block(ChunkSection::index(3, 1, 0)), above);
    // What was read first is the undo.
    assert_eq!(world.write_chunk(0, 0, &mut buf, ChunkWrite::new())?, 1);
    Ok(())
}

fn biomes(ctx: &Ctx<'_>) -> Result<()> {
    let world = ctx.world(WORLD);
    let mut buf = ChunkSections::new();
    let read = |buf: &mut ChunkSections, detail| {
        world.read_chunk(0, 0, [-4], ChunkRead::new().biomes(detail), buf)
    };
    read(&mut buf, BiomeDetail::Cells)?;
    let Some(Biomes::Cells(old)) = buf.section(-4).biomes() else {
        unreachable!("cells were asked for");
    };
    let other = u32::from(old[0] == 0);
    let mut new = [KEEP_BIOME; 64];
    new[1] = other;
    buf.clear();
    buf.section(-4).set_biomes(Biomes::Cells(&new));
    assert_eq!(world.write_chunk(0, 0, &mut buf, ChunkWrite::new())?, 0);
    read(&mut buf, BiomeDetail::Blocks)?;
    let Some(Biomes::Blocks(now)) = buf.section(-4).biomes() else {
        unreachable!("blocks were asked for");
    };
    assert_eq!(now.iter().filter(|b| **b == other).count(), 64);
    assert!(now[4] == other && now[3] != other);
    Ok(())
}

/// The items in the chest, and whether it has a name.
fn contents(buf: &ChunkSections) -> Result<Vec<(i64, bool)>> {
    let entities = buf.block_entities()?;
    Ok(entities
        .iter()
        .map(|c| {
            let items = c.get("Items").and_then(Nbt::as_list).unwrap_or_default();
            let count = items.iter().filter_map(Nbt::as_compound);
            let count = count.filter_map(|i| i.get("count")?.as_i64()).sum();
            (count, c.get("CustomName").is_some())
        })
        .collect())
}

/// Written back as it was read a chest keeps its items once; replaced, it keeps none.
fn chest(ctx: &Ctx<'_>) -> Result<()> {
    let world = ctx.world(WORLD);
    let (x, y, z) = CHEST;
    let at = || {
        Compound::new()
            .with("x", Nbt::Int(x))
            .with("y", Nbt::Int(y))
            .with("z", Nbt::Int(z))
    };
    let stack = Compound::new()
        .with("Slot", Nbt::Byte(0))
        .with("id", "minecraft:stone")
        .with("count", Nbt::Int(64));
    let mut buf = ChunkSections::new();
    let section = buf.section(-4);
    section.fill(BlockState::NONE);
    let index = section.palette_index(state("minecraft:chest"))?;
    section.indices_mut().expect("filled")[ChunkSection::index(x, y, z)] = index;
    buf.set_block_entities(vec![
        at().with("CustomName", "A")
            .with("Items", Nbt::List(vec![Nbt::Compound(stack)])),
    ]);
    let replace = ChunkWrite::new().replace_block_entities();
    assert_eq!(world.write_chunk(0, 0, &mut buf, replace)?, 1);

    let read = ChunkRead::new().block_entities();
    world.read_chunk(0, 0, [-4], read, &mut buf)?;
    assert_eq!(contents(&buf)?, [(64, true)]);
    for write in [ChunkWrite::new(), replace] {
        assert_eq!(world.write_chunk(0, 0, &mut buf, write)?, 0);
        world.read_chunk(0, 0, [-4], read, &mut buf)?;
        assert_eq!(contents(&buf)?, [(64, true)], "{write:?}");
    }
    buf.clear();
    buf.set_block_entities(vec![at()]);
    world.write_chunk(0, 0, &mut buf, replace)?;
    world.read_chunk(0, 0, [-4], read, &mut buf)?;
    assert_eq!(contents(&buf)?, [(0, false)]);
    Ok(())
}

/// What the host refuses reaches the plugin with its code, and nothing is written.
fn refusals(ctx: &Ctx<'_>) {
    let world = ctx.world(WORLD);
    let mut buf = ChunkSections::new();
    let mut read = |x, y, read| {
        let failed = world.read_chunk(x, 0, [-4, y], read, &mut buf);
        assert_eq!(buf.iter().count(), 0);
        failed.expect_err("refused").code()
    };
    assert_eq!(read(1000, -3, ChunkRead::new()), ErrorCode::NotLoaded);
    assert_eq!(read(0, 1000, ChunkRead::new()), ErrorCode::InvalidArgument);

    let mut write = |x, index| {
        let section = buf.section(-4);
        section.fill(state("minecraft:stone"));
        section.indices_mut().expect("filled")[9] = index;
        let failed = world.write_chunk(x, 0, &mut buf, ChunkWrite::new());
        failed.expect_err("refused").code()
    };
    assert_eq!(write(1000, 0), ErrorCode::NotLoaded);
    assert_eq!(write(0, 1), ErrorCode::InvalidArgument);

    // A queued call would wait for the owner it runs on.
    let queued = World(WORLD).read_chunk_queued(0, 0, [-4], ChunkRead::new(), &mut buf);
    assert_eq!(queued.expect_err("refused").code(), ErrorCode::WrongOwner);
    let queued = World(WORLD).write_chunk_queued(0, 0, &mut buf, ChunkWrite::new());
    assert_eq!(queued.expect_err("refused").code(), ErrorCode::WrongOwner);
}

const MANIFEST: &str = r#"
id = "editor"
name = "editor"
version = "1.0.0"
api = "1.0"
library = "editor"
threading = "concurrent"
"#;

extern "C" fn entry() -> *const soulshale_abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Editor>>()
}

/// Set in the child process of the test.
const CHILD: &str = "SOULSHALE_CHUNK_SDK_TEST";
/// Printed once every check passed.
const DONE: &str = "every chunk check passed";

/// The SDK keeps one host per process and the populators' tests link a plugin too: the plugin
/// runs in a process of its own.
#[test]
fn a_plugin_edits_chunks_through_the_sdk() {
    if std::env::var_os(CHILD).is_some() {
        let host = PluginHost::empty();
        host.load_linked(MANIFEST, entry).expect("the plugin loads");
        host.enable_all(&mut NoWorlds);
        host.run_world_tasks(&mut Whole(flat_level()), 1);
        return;
    }
    let name = "chunk_batch::sdk_tests::a_plugin_edits_chunks_through_the_sdk";
    let output = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("the test runs again");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains(DONE),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
