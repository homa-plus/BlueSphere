//! The largest stack a plugin set for a container's slots, a chest's or its own container's: what
//! does not fit stays where it was, and no item is duplicated or lost.

use soulshale_base::Vec3;
use soulshale_data::block::ids as blocks;
use soulshale_protocol::packets::play::serverbound::ContainerInput;

use super::ClickContext;
use super::container::{MenuKind, Storage};
use super::plugin_write_tests::{CHEST, open_chest};
use super::tests::{install_data, level_with, open, request, stack};
use crate::block::container::items_mut;
use crate::inventory::PlayerInventory;
use crate::level::Level;

/// A chest whose slot size a plugin set to 1 (Bukkit's `Inventory.setMaxStackSize`): a
/// shift-click puts one diamond into each free slot and the rest stays in the source slot;
/// nothing is created or lost.
#[test]
fn shift_click_into_a_chest_follows_its_plugin_max_stack() {
    let installed = crate::menu::tests::install_data();
    let data: Option<&soulshale_gamedata::GameData> = Some(&installed);
    let mut level = level_with(CHEST, blocks::CHEST.default_state());
    if let Some(items) = items_mut(&mut level, CHEST) {
        for slot in items.iter_mut().skip(2) {
            *slot = stack("stone", 64);
        }
    }
    assert!(crate::block::ContainerRef::Block(CHEST).set_plugin_max_stack(&mut level, 1));
    let mut inv = PlayerInventory::default();
    inv.items[0] = stack("diamond", 5);
    open(
        &mut inv,
        &mut level,
        request(
            MenuKind::Generic { rows: 3 },
            Storage::Block(CHEST),
            CHEST,
            blocks::CHEST,
        ),
    );
    let mut drops = Vec::new();
    super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
        let ctx = ClickContext { infinite: false };
        super::container::click(
            data,
            view,
            54,
            0,
            ContainerInput::QuickMove,
            ctx,
            &mut drops,
        );
    });
    let chest = crate::block::container::items(&level, CHEST).expect("chest");
    assert_eq!((chest[0].count, chest[1].count), (1, 1));
    assert_eq!(inv.items[0].count, 3);
    assert_eq!(drops, [] as [crate::state::inventory::Drop; 0]);
}

/// A plugin container whose slot size a plugin set to 4: every way a player puts items in leaves
/// the rest where it was, and nothing is created or lost. A stack above the limit stays whole.
#[test]
fn clicks_into_a_plugin_container_follow_its_max_stack() {
    let data = install_data();
    let (mut level, _) = open_chest(&[]);
    let viewer = crate::block::spawner_tests::add_player(
        &mut level,
        Vec3::default(),
        soulshale_config::GameMode::Survival,
    );
    let player = level.entities.player_mut(viewer).expect("viewer");
    player.inventory.items[0] = stack("stone", 40);
    let store = super::SharedContainer::new(9);
    store.set(8, stack("dirt", 20));
    store.set_max_stack(4);
    let title = soulshale_protocol::text::Component::text("plugin");
    let kind = MenuKind::Generic { rows: 1 };
    super::open_shared(&mut level, viewer, kind, title, &store).expect("open");
    let click = |level: &mut Level, slot: i16, button: i8, input: ContainerInput| {
        let mut players = level.entities.lend_players();
        let p = players
            .get_mut(level.entities.player_row(viewer).expect("row"))
            .expect("viewer");
        super::with_view(
            &mut p.inventory,
            level,
            Vec3::default(),
            None,
            None,
            |view| {
                let ctx = ClickContext { infinite: false };
                let mut drops = Vec::new();
                super::container::click(Some(&data), view, slot, button, input, ctx, &mut drops);
                assert_eq!(drops.len(), 0);
            },
        );
        level.entities.restore_players(players);
        let stone = stack("stone", 1).item;
        let count = |s: &crate::item::ItemStack| if s.item == stone { s.count } else { 0 };
        let inside: i32 = store.lock().items.iter().map(count).sum();
        let inventory = &level.entities.player(viewer).expect("viewer").inventory;
        let kept: i32 = inventory.items.iter().map(count).sum();
        let cursor = super::cursor(&level.entities, viewer).map_or(0, |s| count(&s));
        assert_eq!(inside + kept + cursor, 40, "slot {slot} {input:?}");
    };
    let slots = || {
        store.lock().items[..8]
            .iter()
            .map(|s| s.count)
            .collect::<Vec<_>>()
    };
    // The hotbar's first slot is slot 36 of this menu: a number key, then a shift-click.
    click(&mut level, 0, 0, ContainerInput::Swap);
    assert_eq!(slots(), [4, 0, 0, 0, 0, 0, 0, 0]);
    click(&mut level, 36, 0, ContainerInput::QuickMove);
    assert_eq!(slots(), [4; 8]);
    assert_eq!(store.get(8), Some(stack("dirt", 20)));
    for slot in [0, 1, 2, 3] {
        click(&mut level, slot, 0, ContainerInput::QuickMove);
    }
    // A left click, then a drag over two slots, one of them full.
    click(&mut level, 36, 0, ContainerInput::Pickup);
    click(&mut level, 0, 0, ContainerInput::Pickup);
    click(&mut level, 0, 0, ContainerInput::Pickup);
    assert_eq!(slots(), [4, 0, 0, 0, 4, 4, 4, 4]);
    click(&mut level, -999, 0, ContainerInput::QuickCraft);
    click(&mut level, 0, 1, ContainerInput::QuickCraft);
    click(&mut level, 1, 1, ContainerInput::QuickCraft);
    click(&mut level, -999, 2, ContainerInput::QuickCraft);
    assert_eq!(slots(), [4, 4, 0, 0, 4, 4, 4, 4]);
}

/// A workstation's screen over a plugin container: what players put in is there once and stays
/// when the menu closes, and nothing is worked out of it.
#[test]
fn a_workstations_screen_only_keeps_what_is_put_in() {
    let data = install_data();
    let (mut level, _) = open_chest(&[]);
    let mode = soulshale_config::GameMode::Survival;
    let viewer = crate::block::spawner_tests::add_player(&mut level, Vec3::default(), mode);
    for (name, item, slot) in [
        ("crafting", "oak_log", 1),
        ("anvil", "iron_sword", 0),
        ("smithing", "dirt", 3),
        ("stonecutter", "stone", 0),
        ("enchantment", "iron_sword", 0),
        ("loom", "white_banner", 0),
        ("cartography_table", "paper", 1),
        ("grindstone", "iron_sword", 0),
        ("beacon", "diamond", 0),
    ] {
        let kind = super::plugin_kind(&format!("minecraft:{name}")).expect("kind");
        let store = super::SharedContainer::new(kind.container_slots());
        let inv = &mut level.entities.player_mut(viewer).expect("viewer").inventory;
        inv.items.fill(crate::item::ItemStack::EMPTY);
        inv.items[0] = stack(item, 1);
        let title = soulshale_protocol::text::Component::text("plugin");
        super::open_shared(&mut level, viewer, kind, title, &store).expect(name);
        let mut players = level.entities.lend_players();
        let row = level.entities.player_row(viewer).expect("row");
        let inv = &mut players.get_mut(row).expect("viewer").inventory;
        super::with_view(inv, &mut level, Vec3::default(), None, None, |view| {
            let ctx = ClickContext { infinite: false };
            let mut drops = Vec::new();
            let hotbar = i16::try_from(kind.container_slots() + 27).expect("slot");
            for slot in [hotbar, slot] {
                let input = ContainerInput::Pickup;
                super::container::click(Some(&data), view, slot, 0, input, ctx, &mut drops);
            }
            assert!(!view.button(Some(&data), 0, &mut drops), "{name}");
            assert_eq!(drops.len(), 0);
        });
        level.entities.restore_players(players);
        assert!(super::close_for(&mut level, viewer));
        let inside: Vec<_> = store.lock().items.iter().map(|s| s.count).collect();
        assert_eq!(inside.iter().sum::<i32>(), 1, "{name}");
        assert_eq!(
            store.get(usize::try_from(slot).expect("slot")),
            Some(stack(item, 1))
        );
        let inv = &level.entities.player(viewer).expect("viewer").inventory;
        assert!(
            inv.items.iter().all(crate::item::ItemStack::is_empty),
            "{name}"
        );
    }
}
