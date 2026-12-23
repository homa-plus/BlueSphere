//! What plugins refuse of a right click: the block, the item in the hand or both.

use super::{Digging, PlayContext, Swing, any_block_use, is_game_master_block, item_use};
use crate::hooks::{Click, codes::click_part};
use crate::item::{self, ItemStack};
use crate::player::sink::PacketSink;
use soulshale_base::BlockPos;
use soulshale_config::GameMode;
use soulshale_data::block::{BlockKind, BlockState};
use soulshale_protocol::packets::play::clientbound::ContainerCloseClientbound;
use soulshale_protocol::packets::play::serverbound::Hand;

/// The click on a block whose item a plugin refused: the client sends the item's use in the air
/// next.
#[derive(Clone, Debug)]
pub(crate) struct RefusedItem {
    pos: BlockPos,
    hand: Hand,
    stack: ItemStack,
}

/// After a use a plugin refused: the client gets its inventory and whether it uses an item, it
/// may have begun to.
pub(crate) fn resync(ctx: &mut PlayContext<'_>, sink: &dyn PacketSink) {
    ctx.inventory.send_all(sink);
    let using = ctx.survival.as_deref().and_then(|s| s.using_item);
    sink.send(&crate::player::encode::using_item(
        ctx.actor.network_id,
        using,
    ));
}

/// What of a click on `state` is refused before plugins hear of it: the item on cooldown, the
/// block without a menu a spectator clicks.
pub(super) fn refused_before(
    ctx: &PlayContext<'_>,
    pos: BlockPos,
    state: BlockState,
    stack: &ItemStack,
) -> Click {
    let mut refused = 0;
    if ctx
        .survival
        .as_deref()
        .is_some_and(|s| s.cooldowns.is_on_cooldown(stack))
    {
        refused |= click_part::ITEM;
    }
    if ctx.actor.game_mode == GameMode::Spectator
        && ctx.level.level().is_none_or(|level| {
            crate::block::container::spectator_menu_provider(level, state, pos).is_none()
        })
    {
        refused |= click_part::BLOCK;
    }
    Click {
        cancelled: false,
        refused,
    }
}

impl Digging {
    /// Remembers the item a plugin refused of a click on a block (`before` was refused without
    /// it): its use in the air for the same click is refused as well.
    pub(super) fn note_refused_item(
        &mut self,
        ctx: &PlayContext<'_>,
        pos: BlockPos,
        hand: Hand,
        (before, click): (Click, Click),
    ) {
        let plugins = click.refused & !before.refused;
        self.refused_item =
            (!click.cancelled && plugins & click_part::ITEM != 0).then(|| RefusedItem {
                pos,
                hand,
                stack: item_use::held(ctx, hand),
            });
    }

    /// Whether the use in the air belongs to the last click on a block, whose item was refused:
    /// the same item and hand, and the player looks at that block.
    pub(super) fn follows_refused_item(
        &mut self,
        ctx: &PlayContext<'_>,
        hand: Hand,
        (y_rot, x_rot): (f32, f32),
    ) -> bool {
        self.refused_item.take().is_some_and(|last| {
            last.hand == hand
                && item::matches(&last.stack, &item_use::held(ctx, hand))
                && item_use::pov_hit(ctx, y_rot, x_rot, false)
                    .is_some_and(|(pos, _, _)| pos == last.pos)
        })
    }

    /// A plugin refused the clicked block: corrects what the client may have done with it
    /// already (the caller sends the blocks and the inventory).
    pub(super) fn refuse_block(
        &mut self,
        ctx: &mut PlayContext<'_>,
        (hand, pos, state): (Hand, BlockPos, BlockState),
        click: Click,
        sink: &dyn PacketSink,
    ) {
        self.plugin_denied = true;
        if state.block().info().kind == BlockKind::CakeBlock {
            // The client took a bite.
            if let Some(s) = ctx.survival.as_deref_mut() {
                s.resend_health();
            }
        } else if is_game_master_block(state) {
            // The client opened the edit screen.
            sink.send(&ContainerCloseClientbound {
                container_id: ctx
                    .inventory
                    .container
                    .as_ref()
                    .map_or(0, |menu| menu.state.container_id),
            });
        }
        if click.cancelled || click.refused & click_part::PASS != 0 {
            return;
        }
        // As on Paper the click still counts as a use of the block.
        let used = item::item_id(&item_use::held(ctx, hand));
        any_block_use(ctx, hand, pos, used.0);
        if !click.refuses_item() {
            ctx.swings.push((hand, Swing::Use));
            ctx.swings.push((hand, Swing::Use));
        }
    }
}
