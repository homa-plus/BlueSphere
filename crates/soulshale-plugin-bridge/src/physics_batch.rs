//! The physics events of one block change's neighbours, and of the changed block itself, handed
//! to the plugins in one call.

use super::Hooks;
use soulshale_game::hooks::{HookWorld, LentLevel};
use soulshale_game::level::Level;

impl Hooks<'_> {
    /// `GameHooks::physics_batch`.
    pub(super) fn fire_physics_batch(
        &self,
        level: &mut Level,
        read_only: bool,
        source: soulshale_data::block::BlockState,
        entries: &mut [soulshale_game::hooks::PhysicsEntry],
    ) -> Option<usize> {
        const EMPTY: soulshale_abi::events::PhysicsEntry = soulshale_abi::events::PhysicsEntry {
            pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
            state: 0,
            source: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
            cancelled: 0,
        };
        let taker = self.host.physics_batch_taker()?;
        let with_own = entries.last().is_some_and(|e| e.pos == e.source);
        if with_own && !taker.takes_own() {
            return None;
        }
        // Most batches are the neighbours of one position: only a wire's need the long one.
        let (mut few, mut many);
        let batch: &mut [_] = if entries.len() <= 7 {
            few = [EMPTY; 7];
            &mut few
        } else {
            many = [EMPTY; soulshale_game::hooks::MAX_PHYSICS_BATCH + 1];
            &mut many
        };
        let batch = batch.get_mut(..entries.len())?;
        for (out, e) in batch.iter_mut().zip(entries.iter()) {
            let at = |p: soulshale_base::BlockPos| soulshale_abi::BlockPos {
                x: p.x,
                y: p.y,
                z: p.z,
            };
            *out = soulshale_abi::events::PhysicsEntry {
                pos: at(e.pos),
                state: u32::from(e.state.0),
                source: at(e.source),
                cancelled: 0,
            };
        }
        let changed = std::sync::atomic::AtomicU32::new(0);
        let own = std::sync::atomic::AtomicU32::new(0);
        let mut lent = LentLevel::of(level);
        let mut view = if taker.stops() && !read_only {
            let mut view = self.lent_view(&mut lent);
            view.changed = Some(&changed);
            view.own = with_own.then_some(&own);
            view
        } else {
            self.view(HookWorld::of(lent.level))
        };
        let fired = self.host.physics_batch(
            &taker,
            Some(&mut view),
            (self.world, u32::from(source.0)),
            (&changed, with_own.then_some(&own)),
            batch,
        );
        for (e, out) in entries.iter_mut().zip(batch.iter()) {
            e.cancelled = out.cancelled != 0;
        }
        Some(fired)
    }
}
