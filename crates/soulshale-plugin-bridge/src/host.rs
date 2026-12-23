//! What the plugin host needs from the server beyond the plugin API.

use soulshale_plugin_host::{ServerHost, WorldTask};

use super::{Services, chunk_state};

impl ServerHost for Services {
    /// Plugin code: on the plugin threads ([`Services::new`]).
    fn spawn_background(&self, job: Box<dyn FnOnce() + Send>) {
        (self.spawn_background)(job);
    }

    fn shutdown(&self, reason: &str) {
        log::error!("Stopping the server: {reason}");
        if let Some(frame) = self.frame.upgrade() {
            frame.stop();
        }
    }

    fn run_on_world(&self, world: u32, task: WorldTask) -> bool {
        self.batches.run(&self.frame, world, task)
    }

    fn plugin_disabled(&self, plugin: &str, number: u32) {
        if let (Some(global), Some(frame)) = (self.frame.upgrade(), self.frame.upgrade()) {
            chunk_state::plugin_disabled(&*global, &frame, plugin);
            crate::client_views::plugin_disabled(&*global, plugin);
            super::permission_grants::plugin_disabled(&*global, plugin);
            super::structures::plugin_disabled(self, plugin);
            global.parts().systems.answers.plugin_disabled(plugin);
            self.stacks.drafts.plugin_disabled(plugin);
            let parts = global.parts();
            parts.ticking.tick_rate().set_pause_allowed(plugin, true);
            if let Ok(connections) = self.connections() {
                connections.release_configurations(number);
            }
            if parts.systems.packs.plugin_recipes.plugin_disabled(plugin) {
                global.recipes_changed();
            }
        }
    }

    fn request_chunk(
        &self,
        r: soulshale_plugin_host::ChunkRequest<'_>,
    ) -> Result<(), soulshale_abi::Status> {
        let frame = self
            .frame
            .upgrade()
            .ok_or(soulshale_abi::status::WRONG_PHASE)?;
        super::chunk_requests::queue(&frame, r)
    }

    fn release_chunks(&self, world: u32, tokens: Vec<u64>, unload: bool) {
        if let Some(frame) = self.frame.upgrade() {
            super::chunk_requests::queue_release(&frame, world, tokens, unload);
        }
    }

    fn is_operator(&self, player: u128) -> bool {
        self.frame
            .upgrade()
            .is_some_and(|g| g.parts().roster.access.op_level(player).is_some())
    }

    fn take_fake_packet(&self, player: u128) -> Result<Option<Vec<u8>>, soulshale_abi::Status> {
        let frame = self
            .frame
            .upgrade()
            .ok_or(soulshale_abi::status::WRONG_PHASE)?;
        let uuid = crate::player_list::Uuid(player);
        let sink = frame.parts().roster.players.fake_sink(uuid);
        Ok(sink.ok_or(soulshale_abi::status::NOT_FOUND)?.take_kept())
    }

    fn handover(&self) -> Option<&dyn soulshale_plugin_host::Handover> {
        Some(self)
    }

    fn player_world(&self, player: u128) -> Option<u32> {
        let global = self.frame.upgrade()?;
        let players = global.parts().roster.players.snapshot();
        players
            .iter()
            .find(|p| p.uuid.0 == player)
            .map(|p| u32::from(p.world.0))
    }
}
