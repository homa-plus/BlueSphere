//! Crafts of the crafting table and the player's own grid with plugins listening: one event per
//! craft, statistics as Vanilla counts them, and what handlers change stays as they left it.

use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::ids as blocks;
use soulshale_protocol::packets::play::serverbound::ContainerInput::{self, *};

use super::container::{MenuKind, Storage};
use super::tests::{SURVIVAL, install_data, level_with, open, request, stack};
use super::{MenuSlots, click};
use crate::advancements::award::Award;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentMenu, parse_item};
use crate::inventory::{Drop, PlayerInventory};
use crate::item::ItemStack;
use crate::player::acting::OwnMenu;
use crate::player::own_click::OwnClick;

/// Keeps the stacks crafted and runs `write` in the first such event.
struct Crafts {
    write: fn(&mut dyn LentMenu),
    seen: Mutex<Vec<ItemStack>>,
}

impl GameHooks for Crafts {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::ItemCrafted
    }

    fn event_lent(&self, _: HookWorld<'_>, event: &mut Event, _: u128, lent: &mut dyn LentMenu) {
        let mut seen = self.seen.lock().expect("seen");
        seen.push(parse_item(&event.item).expect("item"));
        if seen.len() == 1 {
            (self.write)(lent);
        }
    }
}

/// What a click on the result of `logs` oak logs left.
struct Taken {
    crafts: Vec<ItemStack>,
    counted: i32,
    carried: ItemStack,
    inv: PlayerInventory,
    logs: i32,
    drops: Vec<Drop>,
}

impl Taken {
    /// The items of `name` in the inventory, on the cursor and on the ground.
    fn all(&self, name: &str) -> i32 {
        let item = stack(name, 1).item;
        let slots = (0..36).map(|i| self.inv.get(i));
        slots
            .chain([&self.carried])
            .chain(self.drops.iter().map(|d| &d.stack))
            .filter(|s| !s.is_empty() && s.item == item)
            .map(|s| s.count)
            .sum()
    }
}

fn take(
    table: bool,
    (logs, inv, carried): (i32, PlayerInventory, ItemStack),
    (button, input): (i8, ContainerInput),
    write: fn(&mut dyn LentMenu),
) -> Taken {
    let data = install_data();
    let data = Some(&*data);
    let pos = BlockPos::new(0, 0, 0);
    let mut level = level_with(pos, blocks::CRAFTING_TABLE.default_state());
    let hooks = Arc::new(Crafts {
        write,
        seen: Mutex::default(),
    });
    let (mut inv, mut drops) = (inv, Vec::new());
    let (carried, logs) = if table {
        level.set_hooks(hooks.clone());
        let menu = request(
            MenuKind::Crafting,
            Storage::Local,
            pos,
            blocks::CRAFTING_TABLE,
        );
        open(&mut inv, &mut level, menu);
        super::container::with_view(&mut inv, &mut level, Vec3::default(), None, None, |view| {
            view.set_item(data, 1, stack("oak_log", logs));
            view.menu.state.carried = carried;
            click(data, view, 0, button, input, SURVIVAL, &mut drops);
            (view.menu.state.carried.clone(), view.item(1).count)
        })
        .expect("view")
    } else {
        inv.set_item(data, 1, stack("oak_log", logs));
        inv.menu.carried = carried;
        let menu = OwnMenu {
            inventory: &mut inv,
            level: &mut level,
        };
        let mut own = OwnClick::new(menu, &*hooks, 1);
        click(data, &mut own, 0, button, input, SURVIVAL, &mut drops);
        (inv.menu.carried.clone(), MenuSlots::item(&inv, 1).count)
    };
    let counted = inv.awards.iter().map(|a| match a {
        Award::Stat(_, count) => *count,
        _ => 0,
    });
    Taken {
        counted: counted.sum(),
        crafts: hooks.seen.lock().expect("seen").clone(),
        carried,
        logs: if logs > 0 { logs } else { 0 },
        drops,
        inv,
    }
}

fn empty() -> (i32, PlayerInventory, ItemStack) {
    (5, PlayerInventory::default(), ItemStack::EMPTY)
}

fn counts(crafts: &[ItemStack]) -> Vec<i32> {
    crafts.iter().map(|s| s.count).collect()
}

#[test]
fn every_craft_has_its_event_and_statistic() {
    for table in [true, false] {
        let shift = take(table, empty(), (0, QuickMove), |_| {});
        assert_eq!((counts(&shift.crafts), shift.counted), (vec![4; 5], 20));
        assert_eq!((shift.all("oak_planks"), shift.logs), (20, 0));

        // Ctrl+Q goes on until the grid is empty; Q counts the one item it asked for.
        let all = take(table, empty(), (1, Throw), |_| {});
        assert_eq!((counts(&all.crafts), all.counted), (vec![4; 5], 20));
        assert_eq!(all.all("oak_planks"), 20);
        let one = take(table, empty(), (0, Throw), |_| {});
        assert_eq!((counts(&one.crafts), one.counted), (vec![4], 1));
        assert_eq!((one.all("oak_planks"), one.logs), (4, 4));

        let key = take(table, empty(), (3, Swap), |_| {});
        assert_eq!((counts(&key.crafts), key.counted), (vec![4], 4));
        assert_eq!((key.inv.get(3).count, key.logs), (4, 4));
    }
}

#[test]
fn a_craft_with_room_for_a_part_drops_the_rest() {
    for table in [true, false] {
        let mut inv = PlayerInventory::default();
        (0..36).for_each(|i| inv.set(i, stack("dirt", 64)));
        inv.set(0, stack("oak_planks", 62));
        let full = take(table, (5, inv, ItemStack::EMPTY), (0, QuickMove), |_| {});
        assert_eq!((counts(&full.crafts), full.counted), (vec![4, 2], 2));
        assert_eq!((full.all("oak_planks"), full.logs), (66, 4));
        assert_eq!(full.drops.len(), 1);
    }
}

/// A handler's stack on the cursor, in the hotbar slot or in the grid replaces what was there:
/// the click neither brings the planks back nor adds them to it.
#[test]
fn stacks_of_a_handler_are_not_overwritten_or_grown() {
    let on_cursor: fn(&mut dyn LentMenu) =
        |lent| lent.slots_mut().state().carried = stack("diamond", 2);
    for table in [true, false] {
        let click = take(table, empty(), (0, Pickup), on_cursor);
        assert_eq!((click.all("diamond"), click.all("oak_planks")), (2, 0));
        assert_eq!(click.logs, 4);

        let held = (5, PlayerInventory::default(), stack("oak_planks", 3));
        let merged = take(table, held, (0, Pickup), on_cursor);
        assert_eq!((merged.all("diamond"), merged.all("oak_planks")), (2, 0));

        let key = take(table, empty(), (3, Swap), |lent| {
            lent.inventory_mut().set(3, stack("diamond", 2));
        });
        assert_eq!((key.all("diamond"), key.all("oak_planks")), (2, 0));

        // The grid emptied while a part of the craft found no room: no result stays behind.
        let mut inv = PlayerInventory::default();
        (0..36).for_each(|i| inv.set(i, stack("dirt", 64)));
        inv.set(0, stack("oak_planks", 62));
        let gone = take(table, (5, inv, ItemStack::EMPTY), (0, QuickMove), |lent| {
            let data = install_data();
            lent.slots_mut().set_item(Some(&data), 1, ItemStack::EMPTY);
        });
        assert_eq!((gone.all("oak_planks"), gone.logs), (66, 0));
        assert_eq!(counts(&gone.crafts), [4, 2]);
    }
}

/// While plugins watch stacks fall, Ctrl+Q stops after each: one craft and one stack a step, until
/// the grid is empty or makes something else.
#[test]
fn a_throw_in_steps_makes_one_stack_each() {
    use crate::slots::throw_on;
    let data = install_data();
    let data = Some(&*data);
    let mut inv = PlayerInventory::default();
    inv.set_item(data, 1, stack("oak_log", 3));
    inv.menu.throw_steps = true;
    let mut drops = Vec::new();
    click(data, &mut inv, 0, 1, Throw, SURVIVAL, &mut drops);
    assert_eq!((drops.len(), inv.item(1).count), (1, 2));
    assert!(throw_on(data, &mut inv, SURVIVAL, &mut drops));
    assert_eq!((drops.len(), inv.item(1).count), (2, 1));
    // A handler of the second stack's drop changed the grid.
    inv.set_item(data, 1, stack("birch_log", 1));
    assert!(!throw_on(data, &mut inv, SURVIVAL, &mut drops));
    assert!(!throw_on(data, &mut inv, SURVIVAL, &mut drops));
    assert_eq!((drops.len(), inv.item(1).count), (2, 1));
    assert!(drops.iter().all(|d| d.stack == stack("oak_planks", 4)));
}
