//! What a plugin's handler of a click in a menu over another world's slots changes of the
//! viewer, whose world is not the one the click runs in.

use super::*;
use soulshale_abi::menu_targets::{MenuTarget, menu_owner};
use soulshale_plugin_host::{GlobalWorlds as _, Text};
use soulshale_protocol::packets::play::serverbound::{ContainerClick, ContainerInput, HashedStack};
use soulshale_protocol::sets::ServerboundPlay;

/// Sets the viewer's food to 7 in every click and reads it back.
const PLUGIN: &str = r#"
#include <string.h>
#include "soulshale.h"

static SoulStr str(const char *s) {
    SoulStr out = { (const uint8_t *)s, strlen(s) };
    return out;
}

static const SoulEntities *entities;

static SoulStatus on_event(void *user, SoulContext *ctx, SoulEventHeader *header) {
    SoulUuid player = ((SoulClickEvent *)header)->player;
    SoulValue value;
    memset(&value, 0, sizeof(value));
    value.tag = SOUL_VALUE_TAG_INT;
    value.i = 7;
    SoulStatus status = entities->set(ctx, player, SOUL_PROP_PLAYER_FOOD, &value);
    SoulValue read;
    memset(&read, 0, sizeof(read));
    entities->get(ctx, player, SOUL_PROP_PLAYER_FOOD, &read);
    return read.i == 7 ? status : SOUL_STATUS_ERROR;
}

static SoulStatus load(const SoulHostRoot *host, SoulPluginId plugin) {
    uint16_t minor = 0;
    const SoulEvents *events =
        host->interface(plugin, str(SOUL_EVENTS_NAME), SOUL_EVENTS_MAJOR, SOUL_EVENTS_MINOR, &minor);
    entities =
        host->interface(plugin, str(SOUL_ENTITIES_NAME), SOUL_ENTITIES_MAJOR, SOUL_ENTITIES_MINOR, &minor);
    if (events == NULL || entities == NULL) {
        return SOUL_STATUS_UNSUPPORTED;
    }
    SoulSubscribeSpec spec = { sizeof(SoulSubscribeSpec), SOUL_EVENT_INVENTORY_CLICK, 0, 0, on_event, NULL, NULL };
    uint64_t handler = 0;
    return events->subscribe(plugin, &spec, &handler);
}

static SoulStatus lifecycle(SoulContext *ctx) {
    return SOUL_STATUS_OK;
}

const SoulPluginInfo *soulshale_plugin_abi(void) {
    static SoulPluginInfo info;
    info.size = sizeof(SoulPluginInfo);
    info.abi_major = 1;
    info.panic_strategy = SOUL_PANIC_STRATEGY_UNWIND;
    info.sdk_version = str("c");
    info.target = str(SOUL_TARGET);
    info.load = load;
    info.enable = lifecycle;
    info.disable = lifecycle;
    return &info;
}
"#;

/// The write is queued in the world of the slots, which does not have the viewer: it goes to
/// the viewer's world and applies there in the same tick instead of being lost.
#[test]
fn a_click_across_worlds_changes_its_viewer() {
    const VIEWER: u128 = 0xc11c;
    const OWNER: u128 = 0xc11d;
    let dir = std::env::temp_dir().join(format!("soulshale-remote-click-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    if !respawn::install(&dir, PLUGIN) {
        return;
    }
    let mut server = start_in(&dir, "");
    let _viewer = server.join_unread("Viewer", VIEWER, None, 2);
    let _owner = server.join_unread("Owner", OWNER, None, 2);
    server.step_until_held(WorldId(0), VIEWER);
    server.step_until_held(WorldId(0), OWNER);
    let mut destination = to(&server.services(), WorldId(1));
    destination.pos.y = 95.0;
    let pos = soulshale_abi::BlockPos { x: 0, y: 0, z: 0 };
    let spec = MenuTarget {
        size: soulshale_abi::size_of::<MenuTarget>(),
        kind: menu_owner::PLAYER,
        world: destination.world,
        entity: Uuid::from_u128(OWNER),
        pos,
        other: pos,
        first: 0,
        second: 0,
        reachable: 0,
        session: 1,
    };
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.move_player_now(OWNER, &destination).unwrap();
    let window = worlds
        .open_remote(VIEWER, &spec, "minecraft:generic_9x4", Text::Plain("Items"))
        .unwrap();
    let home = worlds.world(0).unwrap().entities_mut();
    let viewer = home.player_by_uuid(VIEWER).unwrap();
    let player = home.player_mut(viewer).unwrap();
    assert_eq!(player.survival.food.food_level, 20);
    let menu = player.inventory.container.as_mut().unwrap();
    menu.remote
        .as_mut()
        .unwrap()
        .push(ServerboundPlay::ContainerClick(Box::new(ContainerClick {
            container_id: i32::try_from(window).unwrap(),
            state_id: 0,
            slot: 0,
            button: 0,
            input: ContainerInput::Pickup,
            changed: Vec::new(),
            carried: HashedStack { item: None },
        })));
    worlds.tick_menus();
    let home = worlds.world(0).unwrap().entities_mut();
    assert_eq!(home.player(viewer).unwrap().survival.food.food_level, 7);
    drop(worlds);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
