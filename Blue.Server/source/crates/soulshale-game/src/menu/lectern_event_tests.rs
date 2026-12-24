//! Plugin handlers of the lectern events, which change the lectern and the inventory at once: a
//! book is on the lectern, in the inventory or on the ground, never twice and never nowhere.

use std::sync::Arc;

use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_data::block::ids as blocks;

use super::container::{MenuKind, Storage, with_view};
use super::fuzz_tests::book;
use super::tests::{install_data, level_with, open, request, stack};
use crate::block::lectern::{place_book, remove_book};
use crate::block::{Interaction, ItemInteraction, UseContext};
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentLevel, LentMenu};
use crate::inventory::PlayerInventory;
use crate::item::ItemStack;
use crate::level::block_entity::BlockEntity;
use crate::level::{Level, update};

const POS: BlockPos = BlockPos::new(0, 0, 0);

/// A plugin that runs `.1` in every handler of the event `.0`.
#[derive(Debug)]
struct On(EventKind, fn(&mut Level, &mut Event));

impl GameHooks for On {
    fn wants(&self, kind: EventKind) -> bool {
        kind == self.0
    }

    fn event_lent(&self, _: HookWorld<'_>, ev: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        (self.1)(lent.level_mut().expect("the menu lends its level"), ev);
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, ev: &mut Event) {
        (self.1)(lent.level, ev);
    }
}

fn swap(level: &mut Level, _: &mut Event) {
    drop(remove_book(level, POS));
    assert!(place_book(level, None, POS, stack("written_book", 1)));
}

fn break_lectern(level: &mut Level, _: &mut Event) {
    level.set_block(POS, blocks::AIR.default_state(), update::ALL);
}

fn lectern(on: On) -> Level {
    install_data();
    let mut level = level_with(POS, blocks::LECTERN.default_state());
    level.set_hooks(Arc::new(on));
    level
}

/// Opens the lectern's menu for `inv`.
fn look(level: &mut Level, inv: &mut PlayerInventory) {
    let menu = request(MenuKind::Lectern, Storage::Block(POS), POS, blocks::LECTERN);
    open(inv, level, menu);
}

/// The take button (3) or a page button of `inv`'s open menu.
fn press(level: &mut Level, inv: &mut PlayerInventory, button: i32) -> bool {
    let mut drops = Vec::new();
    let done = with_view(inv, level, Vec3::default(), None, None, |view| {
        view.menu.may_build = true;
        view.button(None, button, &mut drops)
    });
    assert_eq!(drops.len(), 0);
    done.unwrap_or(false)
}

fn on_lectern(level: &Level) -> ItemStack {
    match level.block_entity(POS) {
        Some(BlockEntity::Lectern(l)) => l.book.clone(),
        _ => ItemStack::EMPTY,
    }
}

/// The books in the inventory, on the lectern and on the ground.
fn books(level: &Level, invs: &[&PlayerInventory], name: &str) -> (i32, i32, i32) {
    let item = stack(name, 1).item;
    let count = |s: &ItemStack| if s.item == item { s.count } else { 0 };
    let held = invs.iter().flat_map(|i| i.items.iter()).map(count).sum();
    let ground = level
        .entities
        .store
        .ids()
        .filter_map(|id| level.entities.item(id))
        .map(|d| count(&d.stack))
        .sum();
    (held, count(&on_lectern(level)), ground)
}

#[test]
fn a_taken_book_is_there_once_whatever_the_handlers_do() {
    let take = |on: fn(&mut Level, &mut Event)| {
        let mut level = lectern(On(EventKind::LecternTake, on));
        assert!(place_book(&mut level, None, POS, book(3)));
        let mut inv = PlayerInventory::default();
        look(&mut level, &mut inv);
        press(&mut level, &mut inv, 3);
        (level, inv)
    };
    let (level, inv) = take(|_, _| {});
    assert_eq!(books(&level, &[&inv], "writable_book"), (1, 0, 0));
    let (level, inv) = take(|_, ev| ev.cancelled = true);
    assert_eq!(books(&level, &[&inv], "writable_book"), (0, 1, 0));
    // The handler took it itself.
    let (level, inv) = take(|level, _| drop(remove_book(level, POS)));
    assert_eq!(books(&level, &[&inv], "writable_book"), (0, 0, 0));
    // Another book lies there now: that one is taken.
    let (level, inv) = take(swap);
    assert_eq!(books(&level, &[&inv], "writable_book"), (0, 0, 0));
    assert_eq!(books(&level, &[&inv], "written_book"), (1, 0, 0));
    // The broken lectern dropped it.
    let (level, inv) = take(break_lectern);
    assert_eq!(books(&level, &[&inv], "writable_book"), (0, 0, 1));
    // A new lectern in its place keeps its book.
    let (level, inv) = take(|level, ev| {
        break_lectern(level, ev);
        level.set_block(POS, blocks::LECTERN.default_state(), update::ALL);
        assert!(place_book(level, None, POS, stack("written_book", 1)));
    });
    assert_eq!(books(&level, &[&inv], "writable_book"), (0, 0, 1));
    assert_eq!(books(&level, &[&inv], "written_book"), (0, 1, 0));
}

/// The same over a plugin's container: the event asks before the book goes, and two readers of
/// one container get one book.
#[test]
fn a_plugins_lectern_asks_before_the_book_goes() {
    for cancel in [false, true] {
        let take: fn(&mut Level, &mut Event) = if cancel {
            |_, ev| ev.cancelled = true
        } else {
            |_, _| {}
        };
        let mut level = lectern(On(EventKind::LecternTake, take));
        let mode = soulshale_config::GameMode::Survival;
        let store = super::SharedContainer::new(1);
        store.set(0, book(3));
        let readers = [0, 1]
            .map(|_| crate::block::spawner_tests::add_player(&mut level, Vec3::default(), mode));
        for id in readers {
            let title = soulshale_protocol::text::Component::text("plugin");
            super::open_shared(&mut level, id, MenuKind::Lectern, title, &store).expect("open");
        }
        let mut players = level.entities.lend_players();
        let mut got = Vec::new();
        for id in readers {
            let row = level.entities.player_row(id).expect("row");
            let inv = &mut players.get_mut(row).expect("reader").inventory;
            assert!(press(&mut level, inv, 2) || got == [1]);
            press(&mut level, inv, 3);
            got.push(inv.items.iter().map(|s| s.count).sum::<i32>());
        }
        level.entities.restore_players(players);
        let left = store.get(0).expect("slot").count;
        assert_eq!(
            (got, left),
            if cancel {
                (vec![0, 0], 1)
            } else {
                (vec![1, 0], 0)
            }
        );
    }
}

#[test]
fn two_readers_get_one_book() {
    let mut level = lectern(On(EventKind::LecternTake, |_, _| {}));
    assert!(place_book(&mut level, None, POS, book(3)));
    let (mut a, mut b) = (PlayerInventory::default(), PlayerInventory::default());
    look(&mut level, &mut a);
    look(&mut level, &mut b);
    press(&mut level, &mut a, 3);
    press(&mut level, &mut b, 3);
    assert_eq!(books(&level, &[&a, &b], "writable_book"), (1, 0, 0));
}

#[test]
fn a_page_turns_only_on_the_same_lectern() {
    let mut level = lectern(On(EventKind::LecternPage, |level, ev| {
        break_lectern(level, ev);
        level.set_block(POS, blocks::LECTERN.default_state(), update::ALL);
        assert!(place_book(level, None, POS, book(3)));
    }));
    assert!(place_book(&mut level, None, POS, book(3)));
    let mut inv = PlayerInventory::default();
    look(&mut level, &mut inv);
    assert!(!press(&mut level, &mut inv, 2));
    assert!(matches!(level.block_entity(POS), Some(BlockEntity::Lectern(l)) if l.page == 0));
}

#[test]
fn an_inserted_book_stays_in_the_hand_or_lies_on_the_lectern() {
    let insert = |on: fn(&mut Level, &mut Event)| {
        let mut level = lectern(On(EventKind::LecternInsert, on));
        let player = crate::block::spawner_tests::add_player(
            &mut level,
            Vec3::new(2.0, 1.0, 2.0),
            soulshale_config::GameMode::Survival,
        );
        let ctx = UseContext {
            player,
            may_build: true,
            yaw: 0.0,
            face: Direction::Up,
            hit: Vec3::default(),
            infinite: false,
            can_eat: false,
            game_master: false,
            main_hand: true,
            off_hand_item: 0,
            respawn_here: None,
        };
        let mut hand = book(3).with_count(2);
        let done = level.use_item_on(POS, &ctx, &mut hand);
        assert!(matches!(done, ItemInteraction::Done(Interaction::Success)));
        (level, hand.count)
    };
    let (level, hand) = insert(|_, _| {});
    assert_eq!((hand, on_lectern(&level).count), (1, 1));
    let (level, hand) = insert(|_, ev| ev.cancelled = true);
    assert_eq!((hand, on_lectern(&level).count), (2, 0));
    // The player's book takes the place of the handler's.
    let (level, hand) = insert(|level, _| {
        assert!(place_book(level, None, POS, stack("written_book", 1)));
    });
    assert_eq!(hand, 1);
    assert_eq!(on_lectern(&level).item, stack("writable_book", 1).item);
    let (level, hand) = insert(break_lectern);
    assert_eq!((hand, on_lectern(&level).count), (2, 0));
}

/// A plugin's write of the lectern's slot shows on the block, unlike a merge of its data.
#[test]
fn a_written_slot_changes_the_block() {
    let mut level = lectern(On(EventKind::LecternTake, swap));
    let shown = |level: &Level| {
        let state = level.block(POS);
        state.flag(soulshale_data::block::property::HAS_BOOK)
    };
    crate::block::set_lectern_book(&mut level, POS, stack("writable_book", 1));
    assert!(shown(&level) && on_lectern(&level).count == 1);
    crate::block::set_lectern_book(&mut level, POS, ItemStack::EMPTY);
    assert!(!shown(&level) && on_lectern(&level).is_empty());
}
