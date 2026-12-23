//! What a click on a menu is about to do (`ClickEvent::action`), told to the plugins before it
//! runs. It reads the slots through the same rules the click itself follows ([`crate::slots`]).

use soulshale_item::bundle::{self, Contents};
use soulshale_protocol::packets::play::serverbound::ContainerInput;

use crate::hooks::codes::click_action as action;
use crate::item::{self, ItemStack};
use crate::menu::MenuSlots;
use crate::slots::CLICKED_OUTSIDE;

type Data<'a> = Option<&'a soulshale_gamedata::GameData>;

/// The `click_action` code of the click, as the slots and the cursor are now.
pub(crate) fn of(
    data: Data<'_>,
    s: &(impl MenuSlots + ?Sized),
    slot: i16,
    button: i8,
    input: ContainerInput,
) -> u32 {
    let index = usize::try_from(slot).ok().filter(|&i| i < s.slot_count());
    // An empty slot is as one that gives nothing.
    let takes = |i: usize| !s.item(i).is_empty() && s.may_pickup(data, i);
    let carried = &s.state_ref().carried;
    match (input, button) {
        (ContainerInput::Pickup, 0 | 1) if slot == CLICKED_OUTSIDE => match button {
            _ if carried.is_empty() => action::NOTHING,
            0 => action::DROP_ALL_CURSOR,
            _ => action::DROP_ONE_CURSOR,
        },
        (ContainerInput::Pickup, 0 | 1) => {
            index.map_or(action::NOTHING, |i| pickup(data, s, i, button == 0))
        }
        (ContainerInput::QuickMove, 0 | 1) => match index {
            Some(i) if takes(i) => action::MOVE_TO_OTHER_INVENTORY,
            _ => action::NOTHING,
        },
        (ContainerInput::Swap, 0..=8 | 40) => {
            let held = usize::from(button.unsigned_abs());
            match (index, s.inventory_ref().get(held)) {
                (Some(i), held) if held.is_empty() && takes(i) => action::HOTBAR_SWAP,
                (Some(i), held)
                    if !held.is_empty() && s.may_pickup(data, i) && s.may_place(data, i, held) =>
                {
                    action::HOTBAR_SWAP
                }
                _ => action::NOTHING,
            }
        }
        (ContainerInput::Clone, 0 | 2) => match index {
            Some(i) if s.state_ref().creative && carried.is_empty() && !s.item(i).is_empty() => {
                action::CLONE_STACK
            }
            _ => action::NOTHING,
        },
        (ContainerInput::Throw, _) if index.is_none() => action::NOTHING,
        (ContainerInput::Throw, 0 | 1) => match index {
            Some(i) if takes(i) && button == 0 => action::DROP_ONE_SLOT,
            Some(i) if takes(i) => action::DROP_ALL_SLOT,
            _ => action::NOTHING,
        },
        (ContainerInput::PickupAll, _) => {
            let holds = |i: usize| s.collects_from(i) && s.item(i).item == carried.item;
            if index.is_some() && !carried.is_empty() && (0..s.slot_count()).any(holds) {
                action::COLLECT_TO_CURSOR
            } else {
                action::NOTHING
            }
        }
        _ => action::UNKNOWN,
    }
}

/// A left (`primary`) or right click on slot `index`.
fn pickup(data: Data<'_>, s: &(impl MenuSlots + ?Sized), index: usize, primary: bool) -> u32 {
    let (clicked, carried) = (s.item(index), &s.state_ref().carried);
    // What a right click takes out of a bundle.
    let from_bundle = |stack: &ItemStack, some: u32| {
        let contents = Contents::of(stack, None).filter(|_| !primary)?;
        Some(if contents.items.is_empty() {
            action::NOTHING
        } else {
            some
        })
    };
    let or_one = |all: u32, one: u32| if primary { all } else { one };
    if clicked.is_empty() {
        if carried.is_empty() {
            return action::NOTHING;
        }
        return from_bundle(carried, action::PLACE_FROM_BUNDLE)
            .unwrap_or_else(|| or_one(action::PLACE_ALL, action::PLACE_ONE));
    }
    if !s.may_pickup(data, index) {
        return action::NOTHING;
    }
    if carried.is_empty() {
        return from_bundle(clicked, action::PICKUP_FROM_BUNDLE)
            .unwrap_or_else(|| or_one(action::PICKUP_ALL, action::PICKUP_HALF));
    }
    let same = clicked.same_item_same_components(carried);
    if !s.may_place(data, index, carried) {
        // A result slot adds its stack to the one on the cursor.
        let fits = clicked.count + carried.count <= item::max_stack_size(carried);
        return or_nothing(same && fits, action::PICKUP_ALL);
    }
    if same {
        let room = item::max_stack_size(clicked).min(s.container_max(index)) - clicked.count;
        return match room.min(or_one_item(primary, carried.count)) {
            0 => action::NOTHING,
            1 => action::PLACE_ONE,
            n if n == carried.count => action::PLACE_ALL,
            // The slot holds more than it takes: the cursor's stack counts as what is left.
            -1 => action::PICKUP_ONE,
            n if n < 0 => action::PICKUP_SOME,
            _ => action::PLACE_SOME,
        };
    }
    if carried.count > s.slot_max(index) {
        return action::NOTHING;
    }
    into_bundle(
        primary,
        carried,
        clicked,
        [
            action::PICKUP_ALL_INTO_BUNDLE,
            action::PICKUP_SOME_INTO_BUNDLE,
        ],
    )
    .or_else(|| {
        into_bundle(
            primary,
            clicked,
            carried,
            [
                action::PLACE_ALL_INTO_BUNDLE,
                action::PLACE_SOME_INTO_BUNDLE,
            ],
        )
    })
    .unwrap_or(action::SWAP_WITH_CURSOR)
}

fn or_one_item(primary: bool, count: i32) -> i32 {
    if primary { count } else { 1 }
}

fn or_nothing(does: bool, what: u32) -> u32 {
    if does { what } else { action::NOTHING }
}

/// A left click with a bundle and `stack`: what of the stack goes in, `[all, some]` of it.
fn into_bundle(
    primary: bool,
    bundle: &ItemStack,
    stack: &ItemStack,
    [all, some]: [u32; 2],
) -> Option<u32> {
    let contents = Contents::of(bundle, None).filter(|_| primary)?;
    // By weight alone: what no bundle takes, as a shulker box, is told as going in all the same.
    let room = bundle::item_weight(stack).map_or(0, |weight| contents.max_amount(weight));
    Some(match room {
        0 => action::NOTHING,
        n if n >= stack.count => all,
        _ => some,
    })
}

#[cfg(test)]
mod tests;
