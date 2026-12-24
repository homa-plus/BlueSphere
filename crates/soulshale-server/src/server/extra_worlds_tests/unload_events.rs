//! What plugins write in the events of an unload that saves is in the world's files, as on Paper.

use soulshale_abi::BlockPos;
use soulshale_plugin::{BlockState, Concurrent, ConcurrentPlugin, Load, Owner, event};

use super::*;
use crate::server::ServerMsg;
use soulshale_plugin_host::GlobalWorlds as _;

const AT_SAVE: BlockPos = BlockPos { x: 8, y: 80, z: 8 };
const AT_UNLOAD: BlockPos = BlockPos { x: 9, y: 80, z: 8 };

fn stone() -> u32 {
    u32::from(soulshale_data::block::ids::STONE.default_state().0)
}

struct Writer;

impl ConcurrentPlugin for Writer {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        load.on::<event::WorldSave>().handle(|_, ctx, _| {
            let Owner::World(world) = ctx.owner()? else {
                return Ok(());
            };
            ctx.world(world)
                .set_block_quietly(AT_SAVE, BlockState(stone()))
                .map(drop)
        })?;
        load.on::<event::WorldUnload>().handle(|_, ctx, e| {
            ctx.world(e.world())
                .set_block_quietly(AT_UNLOAD, BlockState(stone()))
                .map(drop)
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Writer>>()
}

#[test]
fn writes_of_the_events_of_an_unload_are_saved() {
    let name = "writes_of_the_events_of_an_unload_are_saved";
    if own_process::is_own(module_path!(), name) {
        check_writes(false);
    }
}

#[test]
fn writes_of_the_events_of_an_unload_are_saved_with_world_threads() {
    let name = "writes_of_the_events_of_an_unload_are_saved_with_world_threads";
    if own_process::is_own(module_path!(), name) {
        check_writes(true);
    }
}

fn check_writes(parallel: bool) {
    use soulshale_plugin_host::api::{BlocksRead, ChunksWrite};
    let (dir, mut server) = start(
        &format!("unload-events-{parallel}"),
        &format!(
            "[performance.tick]\nparallel-dimensions = {parallel}\n\n\
                 [extra-worlds.gone]\ngenerator = \"flat\"\n"
        ),
    );
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"writer\"\nname = \"writer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"writer\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("writer", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    let gone = server
        .global
        .world
        .dimensions
        .world("minecraft:gone")
        .unwrap();
    server.step_once();
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.with_world(u32::from(gone.0), &mut |w| {
        let world = w.handle();
        ChunksWrite::load(w, world, 0, 0).unwrap();
        status::OK
    });
    drop(worlds);
    server.unload_world(gone, true).unwrap();
    // The wake-ups the world got before are no tasks that miss it.
    while let Ok(msg) = server.receiver.try_recv() {
        assert!(!matches!(msg, ServerMsg::WorldTask(id, _) if id == gone));
    }

    let spec =
        crate::worlds::WorldSpec::from_config(&soulshale_config::ExtraWorld::new("gone")).unwrap();
    assert_eq!(server.open_world(&spec, false).unwrap(), gone);
    let mut found = Vec::new();
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.with_world(u32::from(gone.0), &mut |w| {
        let world = w.handle();
        ChunksWrite::load(w, world, 0, 0).unwrap();
        for at in [AT_SAVE, AT_UNLOAD] {
            found.push(BlocksRead::get(w, world, at).unwrap());
        }
        status::OK
    });
    drop(worlds);
    assert_eq!(found, [stone(), stone()], "parallel {parallel}");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
