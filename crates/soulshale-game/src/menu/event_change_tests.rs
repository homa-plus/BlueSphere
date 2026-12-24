//! Plugin handlers that change the record of a menu event (what an enchantment costs and adds, what
//! a drag leaves on the cursor): the menu goes on with the changed record.

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::ids as blocks;
use soulshale_protocol::packets::play::serverbound::ContainerInput;

use super::MenuSlots;
use super::container::{MenuKind, Storage, click};
use super::tests::{SURVIVAL, install_data, level_with, open, request, stack};
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentMenu, NewText, item_snbt};
use crate::inventory::PlayerInventory;
use crate::item::ItemStack;
use crate::level::Level;
use std::sync::{Arc, Mutex};

const POS: BlockPos = BlockPos::new(0, 0, 0);

/// Runs `change` on every event and keeps the events as they came.
struct Changes {
    change: fn(&mut Event),
    /// Takes the item out of the table in the enchanting event.
    takes: bool,
    seen: Mutex<Vec<Event>>,
}

impl Changes {
    fn new(change: fn(&mut Event)) -> Changes {
        Changes {
            change,
            takes: false,
            seen: Mutex::default(),
        }
    }

    fn run(&self, event: &mut Event) {
        self.seen.lock().expect("seen").push(event.clone());
        if event.kind != EventKind::EnchantPrepare {
            (self.change)(event);
        }
    }
}

impl GameHooks for Changes {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::EnchantItem
                | EventKind::EnchantPrepare
                | EventKind::BlockExp
                | EventKind::MenuSelect
                | EventKind::BeaconEffect
                | EventKind::PlayerTrade
                | EventKind::TradeSelect
                | EventKind::InventoryDrag
                | EventKind::InventoryClick
        )
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        self.run(event);
    }

    fn event_lent(&self, _: HookWorld<'_>, event: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        if self.takes
            && event.kind == EventKind::EnchantItem
            && let Some(item) = lent.slots_mut().item_mut(0)
        {
            *item = ItemStack::EMPTY;
        }
        self.run(event);
    }
}

/// Presses the first button of an enchanting table over a sword at level 10, with `change` as
/// the plugin of the enchanting event: the table's item and lapis, and the player's level. A
/// menu a plugin opened does the same.
fn enchant(change: fn(&mut Event)) -> (ItemStack, i32, i32) {
    enchant_with(|| Changes::new(change))
}

fn enchant_with(hooks: impl Fn() -> Changes) -> (ItemStack, i32, i32) {
    let table = enchant_in(false, Arc::new(hooks()));
    assert_eq!(table, enchant_in(true, Arc::new(hooks())), "a plugin's");
    table
}

fn enchant_in(plugin: bool, hooks: Arc<Changes>) -> (ItemStack, i32, i32) {
    let data = install_data();
    let mut level = level_with(POS, blocks::ENCHANTING_TABLE.default_state());
    level.set_hooks(hooks);
    let mut inv = PlayerInventory::default();
    let table = request(
        MenuKind::Enchantment,
        Storage::Local,
        POS,
        blocks::ENCHANTING_TABLE,
    );
    open(&mut inv, &mut level, table);
    inv.container.as_mut().expect("menu").plugin = plugin;
    let mut xp = crate::survival::player::Experience {
        level: 10,
        seed: 12345,
        ..Default::default()
    };
    let (item, lapis) = super::container::with_view(
        &mut inv,
        &mut level,
        Vec3::default(),
        Some(&mut xp),
        None,
        |view| {
            for (slot, put) in [
                (0, stack("diamond_sword", 1)),
                (1, stack("lapis_lazuli", 5)),
            ] {
                view.menu.state.carried = put;
                let mut drops = Vec::new();
                super::click(
                    Some(&data),
                    view,
                    slot,
                    0,
                    ContainerInput::Pickup,
                    SURVIVAL,
                    &mut drops,
                );
            }
            assert!(view.menu.data[0] > 0, "an offer: {:?}", view.menu.data);
            assert!(view.button(Some(&data), 0, &mut Vec::new()));
            (view.item(0).clone(), view.item(1).count)
        },
    )
    .expect("view");
    (item, lapis, xp.level)
}

fn enchantments(item: &ItemStack) -> Vec<(String, i32)> {
    let data = install_data();
    super::workstation::crafting_enchantments(item)
        .into_iter()
        .filter_map(|(id, level)| Some((data.enchanting.get(id)?.name.clone(), level)))
        .collect()
}

#[test]
fn an_item_a_handler_takes_out_of_the_table_does_not_come_back() {
    let (item, lapis, level) = enchant_with(|| Changes {
        takes: true,
        ..Changes::new(|e| e.item_out = Some(item_snbt(&stack("golden_sword", 1))))
    });
    assert!(item.is_empty());
    assert_eq!((lapis, level), (5, 10));
}

#[test]
fn a_handler_chooses_the_enchantments_and_the_item() {
    let (item, lapis, level) = enchant(|e| {
        assert_eq!(e.extra, 0, "the button");
        e.text_out = Some(NewText::Plain(r#"{"minecraft:looting":3}"#.to_owned()));
        e.item_out = Some(item_snbt(&stack("golden_sword", 1)));
    });
    assert_eq!(item.item, stack("golden_sword", 1).item);
    assert_eq!(enchantments(&item), [("minecraft:looting".to_owned(), 3)]);
    // The button's price stays.
    assert_eq!((lapis, level), (4, 9));
}

#[test]
fn nothing_is_enchanted_above_the_level_without_enchantments_or_cancelled() {
    let cases: [fn(&mut Event); 3] = [
        |e| e.value = 11,
        |e| e.text_out = Some(NewText::Plain("{}".to_owned())),
        |e| e.cancelled = true,
    ];
    for change in cases {
        let (item, lapis, level) = enchant(change);
        assert_eq!(item, stack("diamond_sword", 1));
        assert_eq!((lapis, level), (5, 10));
    }
}

/// Drags `carried` over `slots` of a chest whose first slot holds `first`: the chest's first three
/// slots, the cursor and the events.
fn drag(
    first: ItemStack,
    carried: ItemStack,
    slots: &[i16],
    change: fn(&mut Event),
) -> (Vec<ItemStack>, ItemStack, Vec<Event>) {
    let data = install_data();
    let mut level: Level = level_with(POS, blocks::CHEST.default_state());
    if let Some(items) = crate::block::container::items_mut(&mut level, POS) {
        items[0] = first;
    }
    let mut inv = PlayerInventory::default();
    let chest = request(
        MenuKind::Generic { rows: 3 },
        Storage::Block(POS),
        POS,
        blocks::CHEST,
    );
    open(&mut inv, &mut level, chest);
    let hooks = Changes::new(change);
    let steps = std::iter::once((-999, 0))
        .chain(slots.iter().map(|&slot| (slot, 1)))
        .chain([(-999, 2)]);
    let (items, cursor) =
        super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
            view.menu.state.carried = carried;
            for (slot, button) in steps {
                let input = ContainerInput::QuickCraft;
                if view.click_events(Some(&data), &hooks, 1, slot, button, input) {
                    let mut drops = Vec::new();
                    super::click(Some(&data), view, slot, button, input, SURVIVAL, &mut drops);
                    assert_eq!(drops.len(), 0);
                }
            }
            let items = (0..3).map(|i| view.item(i).clone()).collect();
            (items, view.menu.state.carried.clone())
        })
        .expect("view");
    (items, cursor, hooks.seen.into_inner().expect("seen"))
}

#[test]
fn a_drag_names_its_results_and_takes_a_changed_cursor() {
    let (first, carried) = (stack("stone", 3), stack("stone", 7));
    let (items, cursor, seen) = drag(first.clone(), carried.clone(), &[0, 1], |_| {});
    let results = [stack("stone", 6), stack("stone", 3), ItemStack::EMPTY];
    assert_eq!((&items[..], &cursor), (&results[..], &stack("stone", 1)));
    let [event] = &seen[..] else {
        panic!("one event: {seen:?}");
    };
    assert_eq!(event.kind, EventKind::InventoryDrag);
    assert_eq!(event.text, "[0,1]");
    assert_eq!(event.other_item, item_snbt(&carried));
    let after = [&results[0], &results[1], &cursor];
    assert_eq!(event.item, crate::hooks::items_snbt(after));

    let (items, cursor, _) = drag(first.clone(), carried.clone(), &[0, 1], |e| {
        e.item_out = Some(item_snbt(&stack("emerald", 2)));
    });
    assert_eq!((&items[..], cursor), (&results[..], stack("emerald", 2)));

    let (items, cursor, _) = drag(first.clone(), carried.clone(), &[0, 1], |e| {
        e.cancelled = true;
    });
    assert_eq!((&items[0], cursor), (&first, carried));
    assert!(items[1].is_empty());
}

/// Vanilla runs a drag over one slot as a click on it, and so do the plugins see it.
#[test]
fn a_drag_over_one_slot_is_a_click() {
    let (first, carried) = (ItemStack::EMPTY, stack("stone", 7));
    let (items, cursor, seen) = drag(first.clone(), carried.clone(), &[2], |_| {});
    assert_eq!((&items[2], &cursor), (&carried, &ItemStack::EMPTY));
    let [event] = &seen[..] else {
        panic!("one event: {seen:?}");
    };
    assert_eq!(
        (event.kind, event.value, event.extra),
        (EventKind::InventoryClick, 2, 0)
    );
    let (items, cursor, _) = drag(first, carried.clone(), &[2], |e| e.cancelled = true);
    assert!(items[2].is_empty());
    assert_eq!(cursor, carried);
}

/// The events of `kind` the hooks saw.
fn seen(hooks: &Changes, kind: EventKind) -> Vec<Event> {
    let seen = hooks.seen.lock().expect("seen");
    seen.iter().filter(|e| e.kind == kind).cloned().collect()
}

/// An item that cannot be enchanted (again) is offered to plugins with the event cancelled.
#[test]
fn offers_for_an_enchanted_item_start_cancelled() {
    let hooks = Arc::new(Changes::new(|_| {}));
    let (item, ..) = enchant_in(true, Arc::clone(&hooks));
    let offers = seen(&hooks, EventKind::EnchantPrepare);
    let enchanted: Vec<bool> = offers.iter().map(|e| e.item == item_snbt(&item)).collect();
    let cancelled: Vec<bool> = offers.iter().map(|e| e.cancelled).collect();
    assert_eq!(cancelled, enchanted);
    // With the old seed and the new one.
    assert_eq!(cancelled.iter().filter(|&&c| c).count(), 2);
}

/// A plugin opens an enchanting table for a player and fills it: the offers are those of the
/// player's seed, asked of plugins at the player's block.
#[test]
fn a_plugins_table_offers_what_the_players_seed_gives() {
    let data = install_data();
    let mut level = level_with(POS, blocks::AIR.default_state());
    level.set_game_data(Some(Arc::clone(&data)));
    let hooks = Arc::new(Changes::new(|_| {}));
    level.set_hooks(hooks.clone());
    let at = Vec3::new(3.5, 2.0, -4.5);
    let mode = soulshale_config::GameMode::Survival;
    let player = crate::block::spawner_tests::add_player(&mut level, at, mode);
    let p = level.entities.player_mut(player).expect("player");
    p.survival.xp.seed = 12345;
    let title = soulshale_protocol::text::Component::text("table");
    let kind = MenuKind::Enchantment;
    super::open_plugin(&mut level, player, kind, title, Vec::new()).expect("open");
    super::with_open_menu(&mut level, player, |slots, _| {
        slots.set_item(Some(&data), 0, stack("diamond_sword", 1));
    });
    let offers = seen(&hooks, EventKind::EnchantPrepare);
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].pos, BlockPos::new(3, 2, -5));
    let p = level.entities.player(player).expect("player");
    let menu = p.inventory.container.as_deref().expect("menu");
    assert_eq!(menu.data[3], 12345);
    let mut random = soulshale_base::random::LegacyRandom::new(12345);
    let base = soulshale_base::random::RandomSource::next_int_bounded(&mut random, 8) + 1;
    let more = soulshale_base::random::RandomSource::next_int_bounded(&mut random, 1);
    assert_eq!(menu.data[0], ((base + more) / 3).max(1));
}

/// A plugin's grindstone or loom without a place works out its results, uses up the inputs
/// once and gives the rest back, without experience or a choice of patterns.
#[test]
fn a_placeless_grindstone_and_loom_work_without_a_block() {
    let data = install_data();
    // The item's default needs the installed registries, which unit tests have none of.
    let mut pattern = stack("creeper_banner_pattern", 1);
    let tag = b"minecraft:pattern_item/creeper";
    let mut value = vec![0, u8::try_from(tag.len()).expect("length")];
    value.extend_from_slice(tag);
    pattern.patch_mut().set(
        soulshale_protocol::components::ids::PROVIDES_BANNER_PATTERNS,
        value.into_boxed_slice(),
    );
    for (kind, items, buttons, taken, back) in [
        (
            MenuKind::Grindstone,
            vec![stack("iron_sword", 1), stack("iron_sword", 1)],
            false,
            "iron_sword",
            0,
        ),
        (
            MenuKind::Loom,
            vec![stack("white_banner", 3), stack("red_dye", 2), pattern],
            true,
            "white_banner",
            4,
        ),
    ] {
        let mut level = level_with(POS, blocks::AIR.default_state());
        level.set_game_data(Some(Arc::clone(&data)));
        let hooks = Arc::new(Changes::new(|_| {}));
        level.set_hooks(hooks.clone());
        let mode = soulshale_config::GameMode::Survival;
        let player = crate::block::spawner_tests::add_player(&mut level, Vec3::default(), mode);
        let title = soulshale_protocol::text::Component::text("plugin");
        super::open_placeless(&mut level, player, kind, title, Vec::new()).expect("open");
        let result = items.len();
        let own = level.entities.player_mut(player).expect("player");
        let mut inv = std::mem::take(&mut own.inventory);
        let at = Vec3::default();
        super::container::with_view(&mut inv, &mut level, at, None, None, |slots| {
            for (i, item) in items.into_iter().enumerate() {
                if i == 2 {
                    assert!(slots.item(result).is_empty() && buttons);
                    assert!(!slots.button(Some(&data), 0, &mut Vec::new()));
                }
                slots.set_item(Some(&data), i, item);
            }
            let slot = i16::try_from(result).expect("slot");
            click(
                Some(&data),
                slots,
                slot,
                0,
                ContainerInput::Pickup,
                SURVIVAL,
                &mut Vec::new(),
            );
        })
        .expect("view");
        level.entities.player_mut(player).expect("player").inventory = inv;
        assert!(seen(&hooks, EventKind::BlockExp).is_empty());
        let inv = &level.entities.player(player).expect("player").inventory;
        assert_eq!(inv.carried().item, stack(taken, 1).item, "{kind:?}");
        assert!(super::close_for(&mut level, player));
        let inv = &level.entities.player(player).expect("player").inventory;
        let held: i32 = inv.items.iter().map(|s| s.count).sum();
        // The result on the cursor and what was left of the inputs.
        assert_eq!(held, 1 + back, "{kind:?}");
    }
}

/// Opens a plugin's menu of `kind` with `items` and hooks that cancel everything (or nothing),
/// runs `act` on it and returns the events of `event` and the menu's slots afterwards.
fn in_plugin_menu(
    kind: MenuKind,
    items: &[ItemStack],
    (event, cancel): (EventKind, bool),
    act: impl FnOnce(&mut super::container::ContainerView<'_>),
) -> (Vec<Event>, Vec<ItemStack>) {
    let data = install_data();
    let mut level = level_with(POS, blocks::AIR.default_state());
    level.set_game_data(Some(Arc::clone(&data)));
    let hooks = Arc::new(Changes::new(if cancel {
        |e| e.cancelled = true
    } else {
        |_| {}
    }));
    level.set_hooks(hooks.clone());
    let mut inv = PlayerInventory::default();
    open(
        &mut inv,
        &mut level,
        request(kind, Storage::Local, POS, blocks::AIR),
    );
    let menu = inv.container.as_mut().expect("menu");
    menu.plugin = true;
    menu.data.resize(kind.data_count(), 0);
    let at = Vec3::default();
    super::container::with_view(&mut inv, &mut level, at, None, None, |view| {
        for (slot, item) in items.iter().enumerate() {
            view.set_item(Some(&data), slot, item.clone());
        }
        act(view);
        (seen(&hooks, event), view.menu.local.clone())
    })
    .expect("view")
}

#[test]
fn a_plugins_stonecutter_and_loom_ask_before_a_pick() {
    let data = install_data();
    let stone = vec![stack("stone", 4)];
    let banner = vec![stack("white_banner", 3), stack("red_dye", 2)];
    for (kind, items, result) in [
        (MenuKind::Stonecutter, stone, 1),
        (MenuKind::Loom, banner, 3),
    ] {
        for cancel in [false, true] {
            let about = (EventKind::MenuSelect, cancel);
            let (events, slots) = in_plugin_menu(kind, &items, about, |view| {
                assert!(view.button(Some(&data), 1, &mut Vec::new()));
            });
            assert_eq!(events.len(), 1, "{kind:?}");
            assert_eq!(slots[result].is_empty(), cancel, "{kind:?}");
        }
    }
}

#[test]
fn a_plugins_beacon_keeps_the_payment_of_a_cancelled_choice() {
    for cancel in [false, true] {
        let about = (EventKind::BeaconEffect, cancel);
        let payment = [stack("diamond", 1)];
        let (events, slots) = in_plugin_menu(MenuKind::Beacon, &payment, about, |view| {
            view.menu.data[0] = 4;
            let speed = i32::from(soulshale_item::effect::MobEffect::SPEED.0);
            assert!(view.update_beacon(Some(speed), None));
            assert_eq!(view.menu.data[1] == 0, cancel);
        });
        assert_eq!(events.len(), 1);
        assert_eq!(slots[0].is_empty(), !cancel);
    }
}

/// A trade with a plugin's merchant: asked once, with no merchant and no experience, before
/// the payment goes; cancelled, both stacks stay.
#[test]
fn a_plugins_merchant_asks_before_a_trade() {
    use soulshale_gamedata::trading::{ItemCost, MerchantOffer, MerchantOffers};
    let data = install_data();
    let cost = ItemCost::new(stack("stone", 1).item, 1);
    let offer = MerchantOffer::new(cost, None, stack("emerald", 2), 0, 5, 0, 0.0, 0);
    for cancel in [false, true] {
        for input in [ContainerInput::Pickup, ContainerInput::QuickMove] {
            let about = (EventKind::PlayerTrade, cancel);
            let (events, slots) = in_plugin_menu(MenuKind::Merchant, &[], about, |view| {
                view.menu.merchant.own = Some(Box::new(MerchantOffers(vec![offer.clone()])));
                view.set_item(Some(&data), 0, stack("stone", 1));
                super::click(Some(&data), view, 2, 0, input, SURVIVAL, &mut Vec::new());
                let own = view.menu.merchant.own.as_deref().expect("offers");
                assert_eq!(own.0[0].uses, i32::from(!cancel));
                let got = view.menu.state.carried.count
                    + view.inv.items.iter().map(|s| s.count).sum::<i32>();
                assert_eq!(got, if cancel { 0 } else { 2 });
            });
            assert_eq!(events.len(), 1, "{input:?}");
            assert_eq!((events[0].other, events[0].flags), (0, 2));
            assert_eq!(slots[0].is_empty(), !cancel);
        }
    }
    let about = (EventKind::TradeSelect, true);
    let (events, slots) = in_plugin_menu(MenuKind::Merchant, &[], about, |view| {
        view.menu.merchant.own = Some(Box::new(MerchantOffers(vec![offer.clone()])));
        view.inv.items[0] = stack("stone", 1);
        view.merchant_select(Some(&data), 0);
    });
    assert_eq!(events.len(), 1);
    assert!(slots[0].is_empty(), "the payment stays in the inventory");
}
