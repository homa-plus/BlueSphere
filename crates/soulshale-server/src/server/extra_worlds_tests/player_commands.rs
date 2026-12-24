//! What a plugin's command does to the player who runs it: the calls that answer something
//! (a menu, a taken item, a placed box, a goal) work at once, as in a task of the world.

use std::sync::Mutex;

use soulshale_game::item::ItemStack as Item;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockBox, BlockState, Container, Goal, Npc, World, abi};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_protocol::packets::play::serverbound::ChatCommand;
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};

use super::*;

/// The unchanged example, so its command stays true.
#[path = "../../../../../examples/shop-menu/src/lib.rs"]
mod shop_menu;

pub(super) const PLAYER: u128 = 0x5409;

/// Links the plugin `id` into a server whose player `PLAYER` runs its commands.
pub(super) fn with_plugin(
    test: &str,
    id: &str,
    entry: extern "C" fn() -> *const abi::PluginInfo,
) -> (PathBuf, Server, InboundSender) {
    let (dir, mut server) = start(test, "");
    let inbound = server.join_unread("Customer", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    let host = server.global.plugin.plugins.clone();
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"{id}\"\n"
    );
    host.load_linked(&manifest, entry)
        .expect("the plugin loads");
    let on = host.enable_linked(id, &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    server.step_once();
    (dir, server, inbound)
}

/// The player types a command, which runs in the next tick.
pub(super) fn types(server: &mut Server, inbound: &InboundSender, command: &str) {
    let command = command.to_owned();
    let packet = ServerboundPlay::ChatCommand(ChatCommand { command });
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
    server.step_once();
}

/// Runs `f` with the player's level.
fn at_player<R>(
    server: &mut Server,
    f: impl FnOnce(&mut soulshale_game::level::Level, soulshale_world::entity::EntityId) -> R,
) -> R {
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let level = worlds.world(0).unwrap().level_mut();
    let id = level.entities.player_by_uuid(PLAYER).unwrap();
    f(level, id)
}

/// The window of the player's open menu.
fn window(server: &mut Server) -> Option<i32> {
    at_player(server, |level, id| {
        let inventory = &level.entities.player(id).unwrap().inventory;
        inventory
            .container
            .as_ref()
            .map(|menu| menu.state.container_id)
    })
}

#[test]
fn the_shop_menu_example_opens_its_menu() {
    if !own_process::is_own(module_path!(), "the_shop_menu_example_opens_its_menu") {
        return;
    }
    let (dir, mut server, inbound) =
        with_plugin("shop-menu", "shop-menu", shop_menu::soulshale_plugin_abi);
    types(&mut server, &inbound, "shop");
    let first = window(&mut server).expect("the command opened the menu");

    // Opened again with an item on the cursor: it goes back to the player, once.
    let log = soulshale_data::item::ids::OAK_LOG.0;
    at_player(&mut server, |level, id| {
        soulshale_game::menu::set_cursor(level, id, Item::new(log, 7)).unwrap();
    });
    types(&mut server, &inbound, "shop");
    let second = window(&mut server).expect("the command opened the menu again");
    assert_ne!(first, second);
    at_player(&mut server, |level, id| {
        let cursor = soulshale_game::menu::cursor(&level.entities, id).unwrap();
        assert!(cursor.is_empty());
        let items = &level.entities.player(id).unwrap().inventory.items;
        let logs: Vec<_> = items.iter().filter(|s| !s.is_empty()).cloned().collect();
        assert_eq!(logs, [Item::new(log, 7)]);
    });

    // Opened by a dead player: the item drops, as the inventory goes with the dead body.
    let dirt = Item::new(soulshale_data::item::ids::DIRT.0, 7);
    at_player(&mut server, |level, id| {
        soulshale_game::menu::set_cursor(level, id, dirt.clone()).unwrap();
        level.entities.player_mut(id).unwrap().survival.health = 0.0;
    });
    types(&mut server, &inbound, "shop");
    at_player(&mut server, |level, id| {
        let items = &level.entities.player(id).unwrap().inventory.items;
        assert!(!items.contains(&dirt), "not in the dead body's inventory");
        let lying: Vec<_> = level
            .entities
            .all_items()
            .map(|(_, item)| &*item.stack)
            .collect();
        assert_eq!(lying, [&dirt]);
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// What `/works` did.
static DONE: Mutex<Option<Result<[u64; 4]>>> = Mutex::new(None);
/// The worlds `/worlds` found: the Nether's and the End's index.
static WORLDS: Mutex<Vec<Option<u32>>> = Mutex::new(Vec::new());

/// The answers of the calls of `/works`: items taken and left, blocks placed, the goal.
fn work(ctx: &Ctx<'_>, uuid: Uuid) -> Result<[u64; 4]> {
    let (player, entity) = (ctx.player(uuid), ctx.entity(uuid));
    let at = entity.location()?;
    let menu = || Menu::chest(1, Text::plain("Works"));
    // The first menu's close must not hit the second one.
    player.open(&menu())?;
    player.close_menu()?;
    player.open(&menu())?;
    entity.set_slot("container.0", &ItemStack::of("minecraft:diamond", 8)?)?;
    let safe = Container::new(9)?;
    let taken = safe.take_from(ctx, uuid, "container.0", 0, 3)?;
    let left = entity.slot("container.0")?.count()?;
    let column = soulshale_base::BlockPos::containing(at.pos.x, 200.0, at.pos.z);
    let above = |dx| BlockPos {
        x: column.x + dx,
        y: column.y,
        z: column.z,
    };
    let area = BlockBox {
        min: above(0),
        max: above(1),
    };
    let stone = BlockState::parse("minecraft:stone")?;
    let world = ctx.world(at.world);
    let placed = world.set_blocks(area, &[stone.0; 2])?;
    let guard = world.spawn_npc(&Npc::player("Guard").ai(true), at.pos, 0.0, 0.0)?;
    let goal = ctx
        .entity(guard)
        .add_goal(Goal::new(1, 0, |_| false, |_, _| {}))?;
    Ok([taken.into(), left.into(), placed, goal])
}

struct Works;

impl Plugin for Works {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.command(Command::literal("works").executes(|_, ctx, inv| {
            *DONE.lock().unwrap() = Some(work(ctx, inv.player()?.uuid()));
            Ok(1)
        }))?;
        load.command(Command::literal("worlds").executes(|_, _, _| {
            *WORLDS.lock().unwrap() = ["world_nether", "world_the_end", "world_other"]
                .map(|name| World::find(name).ok().map(|w| w.0.index))
                .to_vec();
            Ok(1)
        }))?;
        load.command(Command::literal("newworld").executes(|_, _, _| {
            soulshale_plugin::NewWorld::new("world_nether").create()?;
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn works() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Works>>()
}

#[test]
fn a_commands_calls_answer_at_once() {
    if !own_process::is_own(module_path!(), "a_commands_calls_answer_at_once") {
        return;
    }
    let (dir, mut server, inbound) = with_plugin("command-calls", "works", works);
    types(&mut server, &inbound, "works");
    let done = DONE.lock().unwrap().take();
    let [taken, left, placed, goal] = done.unwrap().expect("no call is refused");
    assert_eq!([taken, left, placed], [3, 5, 2]);
    assert_ne!(goal, 0);
    assert!(window(&mut server).is_some(), "the second menu stays open");

    // Bukkit's names of the default world's dimensions.
    types(&mut server, &inbound, "worlds");
    assert_eq!(*WORLDS.lock().unwrap(), [Some(1), Some(2), None]);
    // A world really called so comes first.
    types(&mut server, &inbound, "newworld");
    server.step_until_loaded(WorldId(3));
    types(&mut server, &inbound, "worlds");
    assert_eq!(*WORLDS.lock().unwrap(), [Some(3), Some(2), None]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
