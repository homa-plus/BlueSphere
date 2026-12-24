//! Refusing parts of a player's click.

use soulshale_abi::events::click_part;

use super::InteractEvent;

impl InteractEvent<'_> {
    /// Refuses the clicked block and leaves the item alone: a door stays shut, but the player
    /// may eat. The item is not used on the block either. Only for a click on a block
    /// (`interact::USE_ON_BLOCK`), since events 1.67; [`cancel`](super::Event::cancel) refuses
    /// both.
    pub fn refuse_block(&mut self) {
        self.set_refused(self.refused() | u64::from(click_part::BLOCK));
    }

    /// Refuses the item in the hand and leaves the block alone: the door opens, but nothing is
    /// placed. Its use in the air the client sends next for the same click arrives cancelled.
    /// For a click on a block (`interact::USE_ON_BLOCK`, `interact::LEFT_CLICK_BLOCK`: the block
    /// is hit, but not dug), since events 1.67.
    pub fn refuse_item(&mut self) {
        self.set_refused(self.refused() | u64::from(click_part::ITEM));
    }

    /// Whether the block does nothing: refused by an earlier handler or cancelled.
    pub fn refuses_block(&self) -> bool {
        self.raw().header.cancelled != 0 || self.refused() & u64::from(click_part::BLOCK) != 0
    }

    /// Whether the item does nothing: refused by an earlier handler or cancelled.
    pub fn refuses_item(&self) -> bool {
        self.raw().header.cancelled != 0 || self.refused() & u64::from(click_part::ITEM) != 0
    }
}
