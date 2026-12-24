//! Bone meal a player uses, with a plugin that cancels its growth.

use soulshale_block::PosExt;

use super::*;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld};

/// Cancelled at a block with water at the clicked side, bone meal grows nothing in the water and stays.
#[test]
fn a_player_keeps_cancelled_bone_meal() {
    struct Answer(EventKind, bool);
    impl GameHooks for Answer {
        fn wants(&self, kind: EventKind) -> bool {
            kind == self.0
        }
        fn event(&self, _: HookWorld<'_>, event: &mut Event) {
            event.cancelled = self.1;
        }
    }
    let (dirt, water) = (BlockPos::new(1, -60, 1), BlockPos::new(1, -60, 0));
    let kinds = [EventKind::BlockFertilize, EventKind::GrowthBlocks];
    for (kind, cancel, left) in kinds.map(|k| [(k, false, 1), (k, true, 2)]).concat() {
        let mut world = crate::level::tests::flat_level();
        world.set_block_and_update(dirt, blocks::ROOTED_DIRT.default_state());
        world.set_block_and_update(dirt.below(), blocks::AIR.default_state());
        world.set_block_and_update(water, blocks::WATER.default_state());
        world.set_hooks(Arc::new(Answer(kind, cancel)));
        let mut level = TestLevel {
            world: Some(Box::new(world)),
            ..TestLevel::default()
        };
        let meal = ItemStack::new(soulshale_data::item::ids::BONE_MEAL.0, 2);
        let inventory = with_ctx(None, &mut level, GameMode::Survival, meal, |ctx| {
            ctx.actor.pos = Vec3::new(1.5, -60.0, -0.5);
            let mut packet = use_on(dirt, 0.5);
            packet.face = 2;
            Digging::new().use_item_on(ctx, &packet, &Sink::default());
        });
        assert_eq!(inventory.items[0].count, left);
        assert!(level.block(water).is(blocks::WATER));
        assert_eq!(level.block(dirt.below()).is_air(), cancel);
    }
}
