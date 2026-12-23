use std::sync::Arc;

use soulshale_base::Vec3;
use soulshale_data::item::ids::OAK_LOG;
use soulshale_game::block::Behaviours;
use soulshale_game::item::ItemStack;
use soulshale_game::level::LevelSettings;
use soulshale_game::menu::{self, ClickContext};
use soulshale_protocol::packets::play::serverbound::ContainerInput;
use soulshale_protocol::text::Component;
use soulshale_world::entity::{NetworkId, NetworkIds, Rotation};

use super::*;

/// While a player clicks in a menu of another one's inventory, that player stays in the level:
/// handlers of the click read its armour and living data, and the click moves its live stacks.
#[test]
fn the_owner_of_an_open_inventory_stays_in_the_level() {
    let mut level = Level::new(
        crate::anti_xray::tests::flat_chunks(),
        LevelSettings::default(),
        Arc::new(Behaviours::vanilla()),
        Arc::new(NetworkIds::new()),
        0,
    );
    let logs = |count| ItemStack::new(OAK_LOG.0, count);
    let [viewer, owner] = [1, 2].map(|i| {
        level.entities.spawn_player_as(
            NetworkId(i),
            u128::from(i.unsigned_abs()),
            Vec3::ZERO,
            Rotation::default(),
            PlayerData::placeholder(),
        )
    });
    level.entities.player_mut(owner).unwrap().inventory.items[0] = logs(7);
    let title = Component::text("other");
    assert!(menu::open_player_storage(&mut level, viewer, owner, false, title).is_some());
    let row = level.entities.player_row(viewer).unwrap();
    let mut players = level.entities.lend_players();
    let with_packet_player = crate::players::joining::with_packet_player;
    with_packet_player(
        &mut level,
        &mut players,
        row,
        viewer,
        true,
        |p: &mut PlayerData, level: &mut Level| {
            let peer = level.entities.player(owner).expect("the owner");
            assert_eq!(peer.inventory.items[0], logs(7));
            menu::with_view(&mut p.inventory, level, Vec3::ZERO, None, None, |view| {
                let ctx = ClickContext { infinite: false };
                let input = ContainerInput::Pickup;
                menu::click(None, view, 0, 0, input, ctx, &mut Vec::new());
            });
            let peer = level.entities.player(owner).expect("the owner");
            assert!(peer.inventory.items[0].is_empty());
        },
    );
    level.entities.restore_players(players);
    assert_eq!(menu::cursor(&level.entities, viewer), Some(logs(7)));
    assert!(level.entities.player(owner).unwrap().inventory.items[0].is_empty());
}
