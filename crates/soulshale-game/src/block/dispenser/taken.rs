//! The item a dispenser takes out of its slot while it dispenses it.
//!
//! Vanilla writes the slot after the behaviour, so the events in between (a shot, dropped or
//! spawned item) would still show the item that is on its way: a plugin that empties the slot there
//! would have it too. With plugins the slot holds only what stays, and gets the item back when the
//! behaviour did not use it.

use super::{ContainerRef, Source, set_item, spawn_dispensed};
use crate::item::ItemStack;
use crate::state::Level;

/// Takes the item that goes out of the slot, which held `stack`.
pub(super) fn take_out(level: &mut Level, source: Source, stack: &ItemStack) {
    if level.has_plugins() {
        let mut rest = stack.clone();
        rest.shrink(1);
        ContainerRef::Block(source.pos).set(level, source.slot, rest);
    }
}

/// Puts what the behaviour left of the stack, `remaining`, into the slot. What did not go out drops
/// in front when a plugin's write to the dispenser waits, which would replace it or come too late.
/// Whether the slot holds `remaining`.
pub(super) fn put_back(level: &mut Level, source: Source, mut remaining: ItemStack) -> bool {
    let rest = ContainerRef::Block(source.pos).get(level, source.slot);
    if remaining == rest || !level.slots_wait(source.pos) {
        set_item(level, source, remaining);
        return true;
    }
    if remaining.same_item_same_components(&rest) {
        remaining.shrink(rest.count);
    }
    if !remaining.is_empty() {
        level.while_moving_items(|level| {
            spawn_dispensed(level, source.pos, source.facing, remaining);
        });
    }
    false
}
