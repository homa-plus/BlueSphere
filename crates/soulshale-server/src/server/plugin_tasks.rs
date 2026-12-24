//! The place of the players' input and of the plugins' global tasks in a server tick.

use std::sync::Arc;

use super::Server;
use super::lent::LentWorlds;
use crate::world::{WorldId, WorldTask};

impl Server {
    /// After G1, at the same place in every tick whether or not it has the joint input phase:
    /// that phase when the tick has it (`input`: not in held ticks), then the plugins' global
    /// tasks, before the clocks advance. As Paper's scheduler runs after the packets that came
    /// between ticks and before `tickChildren` advances the time, a task a packet's handler
    /// scheduled for the next tick runs in this one and sees the time the packet saw. A plugin
    /// reload G1 started skips the input (no player acts while the plugins are off) but still
    /// runs the tasks before the tick is held, as held ticks run them. Returns the cross-world
    /// work the input queued, for the world phase.
    pub(super) fn input_and_plugin_tasks(&mut self, input: bool) -> Vec<Vec<(WorldId, WorldTask)>> {
        let global = Arc::clone(&self.global);
        let tick = self.tick_count;
        let mut outboxes = self.new_outboxes();
        let joint = if input && self.plugin_reload.is_none() {
            crate::world::decide_shared_input(&global)
        } else {
            crate::world::clear_shared_input(&global);
            false
        };
        {
            let mut worlds = LentWorlds::new(self);
            if joint {
                worlds.input(&mut outboxes);
            }
            if global
                .plugin
                .paused
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                global.plugin.plugins.run_paused_tasks(tick, &mut worlds);
            } else {
                global.plugin.plugins.run_global_tasks(tick, &mut worlds);
            }
        }
        crate::plugins::permission_grants::expire(&*self.frame, tick);
        // Not while the plugins are off: their answers would be missing in the trees.
        if self.plugin_reload.is_none() {
            crate::plugins::permission_grants::announced(&*self.frame, &mut self.waiting_trees);
        }
        self.plugin_reload_tick();
        outboxes
    }
}
