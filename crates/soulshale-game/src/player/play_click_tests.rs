//! Clicks whose block or item a plugin refused.

use super::*;

/// Refuses parts of every click on a block and remembers the uses in the air and whether they
/// came cancelled.
#[derive(Default)]
struct Refuse(u32, Mutex<Vec<bool>>);

impl crate::hooks::GameHooks for Refuse {
    fn wants(&self, kind: crate::hooks::EventKind) -> bool {
        kind == crate::hooks::EventKind::PlayerInteract
    }

    fn player_interact(
        &self,
        _: crate::hooks::HookWorld<'_>,
        _: u128,
        action: u32,
        _: u32,
        _: &ItemStack,
        _: Option<crate::hooks::InteractBlock>,
        mut click: Click,
    ) -> Click {
        if action == crate::hooks::codes::interact::USE_ON_BLOCK {
            click.refused |= self.0;
        } else {
            self.1.lock().unwrap().push(click.cancelled);
        }
        click
    }
}

/// A click whose block a plugin refused places nothing either, one whose item it refused keeps
/// the stack; the client gets both back. The item's use in the air for the same click comes
/// cancelled only after its item was refused, and once.
#[test]
fn refused_parts_of_a_click() {
    use crate::hooks::codes::click_part::{BLOCK, ITEM, PASS};
    let data: Option<&soulshale_gamedata::GameData> = None;
    let stone = ItemStack::new(soulshale_data::item::ids::STONE.0, 2);
    let above = BlockPos::new(1, 0, 0);
    // What is refused, whether the block is placed, the swings, the uses in the air.
    let cases = [
        (0, true, 2, [false, false]),
        (BLOCK, false, 2, [false, false]),
        (BLOCK | PASS, false, 0, [false, false]),
        (ITEM, false, 0, [true, false]),
        (BLOCK | ITEM, false, 0, [true, false]),
    ];
    for (refused, placed, swings, air) in cases {
        let hooks = Refuse(refused, Mutex::default());
        let mut level = TestLevel::default();
        let sink = Sink::default();
        let mut digging = Digging::new();
        let inventory = with_hooks(
            data,
            &mut level,
            GameMode::Survival,
            stone.clone(),
            &hooks,
            |ctx| {
                digging.use_item_on(ctx, &use_on(FLOOR, 1.0), &sink);
                assert_eq!(ctx.swings.len(), swings, "{refused}");
                let (yaw, pitch) = look_at(ctx, FLOOR);
                digging.use_item(ctx, Hand::MainHand, 4, yaw, pitch);
                digging.use_item(ctx, Hand::MainHand, 5, yaw, pitch);
            },
        );
        assert_eq!(level.block(above).is_air(), !placed, "{refused}");
        assert_eq!(inventory.items[0].count, 2 - i32::from(placed), "{refused}");
        assert_eq!(
            inventory_resends(&sink),
            usize::from(refused != 0),
            "{refused}"
        );
        assert_eq!(*hooks.1.lock().unwrap(), air, "{refused}");
    }
}

/// The look from the player's eyes at the middle of the block's top.
#[allow(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "angles in degrees, as a client sends them"
)]
fn look_at(ctx: &PlayContext<'_>, pos: BlockPos) -> (f32, f32) {
    let eye = ctx.actor.eye();
    let (x, y, z) = (
        f64::from(pos.x) + 0.5 - eye.x,
        f64::from(pos.y) + 1.0 - eye.y,
        f64::from(pos.z) + 0.5 - eye.z,
    );
    let yaw = (-x).atan2(z).to_degrees();
    let pitch = (-y).atan2(x.hypot(z)).to_degrees();
    (yaw as f32, pitch as f32)
}
