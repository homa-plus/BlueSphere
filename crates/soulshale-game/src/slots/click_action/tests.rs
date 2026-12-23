//! What the event says a click does is what the click then does, for every kind of click and
//! many slots, cursors and hotbar stacks.

use std::sync::Mutex;

use soulshale_item::bundle::Contents;
use soulshale_protocol::packets::play::serverbound::ContainerInput;

use crate::hooks::codes::click_action as action;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentMenu};
use crate::inventory::PlayerInventory;
use crate::item::{ItemStack, max_stack_size};
use crate::menu::tests::{install_data, stack};
use crate::slots::{CLICKED_OUTSIDE, ClickContext, MenuSlots};

/// Keeps the action of the last click.
#[derive(Default)]
struct Told(Mutex<Option<f64>>);

impl GameHooks for Told {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::InventoryClick
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        *self.0.lock().expect("told") = Some(event.amount);
    }

    fn event_lent(&self, world: HookWorld<'_>, event: &mut Event, _: u128, _: &mut dyn LentMenu) {
        self.event(world, event);
    }
}

const HEAD: usize = 5;
const STORAGE: usize = 9;
const HOTBAR: usize = 36;
const HOTBAR_KEY: i8 = 3;

/// A bundle holding `inside`, as a click puts it in.
fn bundle(inside: &[ItemStack]) -> ItemStack {
    let data = install_data();
    let mut inv = PlayerInventory::default();
    inv.menu.carried = stack("bundle", 1);
    for stack in inside {
        *inv.item_mut(STORAGE).expect("slot") = stack.clone();
        let ctx = ClickContext { infinite: false };
        let (slot, input) = (9, ContainerInput::Pickup);
        inv.click(Some(&data), slot, 0, input, ctx, &mut Vec::new());
        assert!(inv.item(STORAGE).is_empty(), "{stack:?} does not fit");
    }
    inv.menu.carried.clone()
}

fn held(stack: &ItemStack) -> i32 {
    Contents::of(stack, None).map_or(0, |c| c.items.iter().map(|s| s.count).sum())
}

/// Every item of the stacks, those in bundles (also in one another) too.
fn items<'a>(stacks: impl IntoIterator<Item = &'a ItemStack>) -> i32 {
    let stacks = stacks.into_iter().filter(|s| !s.is_empty());
    let count = |s: &ItemStack| s.count + Contents::of(s, None).map_or(0, |c| items(&c.items));
    stacks.map(count).sum()
}

/// Whether the click did what `told` says: the slot, the cursor and the key's slot before
/// and after, and how much dropped.
fn did(told: u32, before: [&ItemStack; 3], after: [&ItemStack; 3], dropped: i32) -> bool {
    let ([slot, cursor, key], [new_slot, new_cursor, new_key]) = (before, after);
    let equal = |a: &ItemStack, b: &ItemStack| a.count == b.count && a.same_item_same_components(b);
    let kept = std::iter::zip(before, after).all(|(a, b)| equal(a, b));
    let same = kept && dropped == 0;
    let slot_lost = slot.count - new_slot.count;
    let cursor_lost = cursor.count - new_cursor.count;
    let picked = new_cursor.count == slot_lost + cursor.count && slot_lost > 0;
    let placed = new_slot.count - slot.count == cursor_lost && cursor_lost > 0;
    match told {
        action::NOTHING => same,
        action::PICKUP_ALL => picked && new_slot.is_empty(),
        action::PICKUP_HALF => picked && slot_lost == (slot.count + 1) / 2,
        action::PLACE_ALL => placed && new_cursor.is_empty(),
        action::PLACE_SOME => placed && !new_cursor.is_empty() && cursor_lost > 1,
        action::PLACE_ONE => placed && cursor_lost == 1,
        action::SWAP_WITH_CURSOR => new_slot == cursor && new_cursor == slot,
        action::DROP_ALL_CURSOR => new_cursor.is_empty() && dropped == cursor.count,
        action::DROP_ONE_CURSOR => cursor_lost == 1 && dropped == 1,
        action::DROP_ALL_SLOT => new_slot.is_empty() && dropped == slot.count,
        action::DROP_ONE_SLOT => slot_lost == 1 && dropped == 1,
        // A full inventory leaves it, here there is room.
        action::MOVE_TO_OTHER_INVENTORY => new_slot.is_empty() && new_cursor == cursor,
        // A slot that holds fewer leaves the rest at the key.
        action::HOTBAR_SWAP => {
            let split = new_slot.count + new_key.count == key.count && !new_slot.is_empty();
            equal(new_key, slot) && equal(new_slot, key) || split
        }
        action::CLONE_STACK => new_slot == slot && new_cursor.count == max_stack_size(slot),
        // A full cursor collects nothing more.
        action::COLLECT_TO_CURSOR => new_cursor.count >= cursor.count,
        action::PICKUP_FROM_BUNDLE => cursor.is_empty() && held(new_slot) < held(slot),
        action::PLACE_FROM_BUNDLE => slot.is_empty() && held(new_cursor) < held(cursor),
        action::PICKUP_ALL_INTO_BUNDLE => {
            new_slot.is_empty() && held(new_cursor) - held(cursor) == slot.count
        }
        action::PICKUP_SOME_INTO_BUNDLE => {
            !new_slot.is_empty() && slot_lost > 0 && held(new_cursor) - held(cursor) == slot_lost
        }
        action::PLACE_ALL_INTO_BUNDLE => {
            new_cursor.is_empty() && held(new_slot) - held(slot) == cursor.count
        }
        action::PLACE_SOME_INTO_BUNDLE => {
            !new_cursor.is_empty() && cursor_lost > 0 && held(new_slot) - held(slot) == cursor_lost
        }
        _ => false,
    }
}

/// Where Paper's name differs from what moves, the one of what does.
fn as_paper(
    told: u32,
    input: ContainerInput,
    slot: Option<usize>,
    inv: &PlayerInventory,
    [in_slot, cursor, _]: &[ItemStack; 3],
    after: &ItemStack,
) -> u32 {
    let refused = slot
        .is_some_and(|s| !cursor.is_empty() && !inv.may_place(Some(&install_data()), s, cursor));
    match told {
        // A stack over an empty slot counts as placed, also where the slot refuses it.
        action::PLACE_ALL | action::PLACE_ONE | action::PLACE_FROM_BUNDLE
            if in_slot.is_empty() && refused =>
        {
            action::NOTHING
        }
        // All of the stack, also where the slot takes one.
        action::PLACE_ALL if in_slot.is_empty() && slot == Some(HEAD) && cursor.count > 1 => {
            action::PLACE_ONE
        }
        // The drop key with a stack on the cursor.
        action::DROP_ONE_SLOT | action::DROP_ALL_SLOT if !cursor.is_empty() => action::NOTHING,
        // A bundle takes an equal one, as no other equal stacks do, and what is in a slot that
        // refuses the bundle.
        action::NOTHING
            if input == ContainerInput::Pickup
                && after.is_empty()
                && Contents::of(cursor, None).is_some()
                && (refused || in_slot.same_item_same_components(cursor)) =>
        {
            action::PICKUP_ALL_INTO_BUNDLE
        }
        _ => told,
    }
}

#[test]
fn a_click_does_what_its_event_says() {
    use ContainerInput::{Clone, Pickup, PickupAll, QuickMove, Swap, Throw};
    let data = install_data();
    let stacks = [
        ItemStack::EMPTY,
        stack("stone", 1),
        stack("stone", 2),
        stack("stone", 10),
        stack("stone", 63),
        stack("stone", 64),
        stack("dirt", 7),
        stack("ender_pearl", 16),
        stack("diamond_sword", 1),
        stack("iron_helmet", 1),
        stack("carved_pumpkin", 3),
        bundle(&[]),
        bundle(&[stack("stone", 5)]),
        bundle(&[stack("dirt", 60)]),
        bundle(&[stack("dirt", 32), stack("stone", 32)]),
    ];
    let clicks = [
        (Pickup, 0),
        (Pickup, 1),
        (QuickMove, 0),
        (QuickMove, 1),
        (Swap, HOTBAR_KEY),
        (Swap, 40),
        (Clone, 2),
        (Throw, 0),
        (Throw, 1),
        (PickupAll, 0),
    ];
    let mut seen = std::collections::BTreeSet::new();
    let mut wrong = std::collections::BTreeMap::new();
    let slots = [None, Some(HEAD), Some(STORAGE), Some(HOTBAR)];
    for (slot, (input, button)) in slots.into_iter().flat_map(|s| clicks.map(|c| (s, c))) {
        if slot.is_none() && input != Pickup {
            continue;
        }
        let swaps = input == Swap;
        for in_slot in &stacks {
            // The slot refuses everything else.
            let helmet = in_slot.is_empty() || in_slot.item == stack("iron_helmet", 1).item;
            if slot == Some(HEAD) && !helmet {
                continue;
            }
            for (on_cursor, in_key) in stacks
                .iter()
                .flat_map(|c| stacks.iter().map(move |k| (c, k)))
            {
                // A key's stack matters to that key alone, the cursor to the other clicks.
                if !if swaps { on_cursor } else { in_key }.is_empty() {
                    continue;
                }
                for infinite in [false, true] {
                    let mut inv = PlayerInventory::default();
                    if let Some(slot) = slot {
                        *inv.item_mut(slot).expect("slot") = in_slot.clone();
                    }
                    let key = if button == 40 { 45 } else { HOTBAR + 3 };
                    *inv.item_mut(key).expect("slot") = in_key.clone();
                    inv.menu.carried = on_cursor.clone();
                    inv.menu.creative = infinite;
                    let at = slot.map_or(CLICKED_OUTSIDE, |s| i16::try_from(s).expect("slot"));
                    let told = Told::default();
                    let click = (at, button, input);
                    assert!(crate::inventory::click_events(
                        &mut inv,
                        Some(&data),
                        &told,
                        1,
                        click
                    ));
                    let told = told.0.into_inner().expect("told").expect("an event");
                    let told = (0..64)
                        .find(|&a| (f64::from(a) - told).abs() < 0.5)
                        .expect("an action");
                    let before = inv.clone();
                    let mut drops = Vec::new();
                    let ctx = ClickContext { infinite };
                    inv.click(Some(&data), at, button, input, ctx, &mut drops);
                    let read = |inv: &PlayerInventory| {
                        let slot = slot.map_or(ItemStack::EMPTY, |s| inv.item(s).clone());
                        [slot, inv.menu.carried.clone(), inv.item(key).clone()]
                    };
                    let dropped = drops.iter().map(|d| d.stack.count).sum();
                    let (old, new) = (read(&before), read(&inv));
                    let told = as_paper(told, input, slot, &inv, &old, &new[0]);
                    if !did(told, old.each_ref(), new.each_ref(), dropped) {
                        wrong
                            .entry((slot, button, format!("{input:?}"), told))
                            .or_insert(format!(
                                "creative {infinite}: {old:?} became {new:?}, {dropped} dropped"
                            ));
                    }
                    if input != Clone {
                        let all = |inv: &PlayerInventory| {
                            let slots = (0..46).map(|i| inv.item(i).clone());
                            slots.chain([inv.menu.carried.clone()]).collect::<Vec<_>>()
                        };
                        let left = items(&all(&inv)) + items(drops.iter().map(|d| &d.stack));
                        assert_eq!(items(&all(&before)), left, "{click:?} {old:?} {new:?}");
                    }
                    seen.insert(told);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The ones left need a slot that holds more than it may, which no click makes.
    let every = action::NOTHING..=action::PLACE_SOME_INTO_BUNDLE;
    let missing: Vec<u32> = every.filter(|a| !seen.contains(a)).collect();
    assert_eq!(missing, [action::PICKUP_SOME, action::PICKUP_ONE]);
}
