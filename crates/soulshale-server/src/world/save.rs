//! A world's save (`saveEverything`): the players, the dimension's saved data and the chunks,
//! in full or as a journal cut.

use std::sync::Arc;

use super::ServerWorld;

impl ServerWorld {
    /// Saves the world like Vanilla (`saveEverything`): the players always, the chunks and the
    /// dimension's saved data unless `skip_chunks` (`/save-off`). `flush` waits until the
    /// chunks are written and committed (shutdown, `/save-all flush`); otherwise a save round
    /// starts that captures them from the remaining time of the next ticks. Without `full`
    /// but with the journal it writes as a journal cut (`Level::save_cut`).
    pub(crate) fn save(&mut self, flush: bool, skip_chunks: bool, full: bool) {
        log::debug!("Saving {} (flush: {flush})", self.dimension);
        if !skip_chunks {
            // Ahead of the players: an item a plugin moves in the event is saved in one place.
            self.fire_save();
        }
        self.players.save_all(&self.level);
        if skip_chunks {
            // Like the main world's, with `/save-off` too.
            self.save_values();
        } else {
            let journal = self.frame.global.world.level.writer().journal().is_some();
            self.save_world_with(flush, full || flush || !journal);
        }
    }

    /// [`ServerWorld::save`] whose round runs in the next ticks; with `flush` it has the stored
    /// entities of every chunk and the light of every block changed so far.
    pub(crate) fn save_in_ticks(&mut self, flush: bool, skip_chunks: bool, full: bool) {
        if flush && !skip_chunks {
            self.level.load_pending_entities();
        }
        self.save(false, skip_chunks, full || flush);
        if flush && !skip_chunks {
            self.level.chunks.save_with_light();
        }
    }

    /// The plugins' `WORLD_SAVE`. What they write in it is in the world when it returns, so the
    /// save has it, as on Paper: after an unload no later save would.
    pub(crate) fn fire_save(&mut self) {
        if let Some(hooks) = self
            .level
            .hooks_for(soulshale_game::hooks::EventKind::WorldSave)
        {
            hooks.event(
                soulshale_game::hooks::HookWorld::of(&self.level),
                &mut soulshale_game::hooks::Event::new(soulshale_game::hooks::EventKind::WorldSave),
            );
            let global = Arc::clone(&self.frame.global);
            self.apply_waiting_writes(&global);
        }
    }

    /// Saves the world's own game rules, weather, clocks and difficulty; the main world's are
    /// saved with the server's ([`crate::level::LevelState::save`]).
    fn save_values(&self) {
        let world = &self.frame.global.world;
        if self.id == super::WorldId(0) {
            return;
        }
        world
            .level
            .save_values(self.own_values.as_ref(), &self.data);
        // `/setworldspawn` gives a world of the default world a spawn of its own as well then.
        if self.own_values.is_some()
            && self.extra_spawn.is_none()
            && let Some(at) = self.level.own_spawn.get()
        {
            let spawn = soulshale_storage::level_dat::Spawn {
                dimension: self.dimension.clone(),
                pos: at.pos.map(soulshale_base::math::floor),
                yaw: at.yaw,
                pitch: at.pitch,
            };
            crate::plugins::block_spawn::store_own_spawn(&self.data, world.extra_data, &spawn);
        }
    }

    /// Takes the values of its own the world was opened with ([`Self::save_values`]).
    pub(crate) fn set_own_values(
        &mut self,
        own: Option<soulshale_server_state::world_values::OwnValues>,
    ) {
        self.own_values = own;
    }

    pub(crate) fn save_world(&mut self, flush: bool) {
        self.save_world_with(flush, true);
    }

    fn save_world_with(&mut self, flush: bool, full: bool) {
        self.save_values();
        if let Some(border) = self.level.border.take_dirty() {
            self.data.write(crate::border::SAVED_DATA, border.to_nbt());
        }
        if self.level.structure_refs().take_dirty() {
            self.data.write(
                soulshale_game::level::STRUCTURE_REFS_SAVED_DATA,
                self.level.structure_refs().to_nbt(),
            );
        }
        if self.level.forced.take_dirty() | std::mem::take(&mut self.tickets_dirty) {
            crate::chunk_tickets::save(&self.data, &self.level, &self.saved_tickets());
        }
        if let (Some(extra), Some(spawn)) = (&mut self.extra_spawn, self.level.own_spawn.get())
            && extra.submitted != spawn
        {
            extra.save(
                spawn,
                &self.dimension,
                &self.data,
                &self.frame.global.world.level,
                &self.level.values,
            );
        }
        self.data.save();
        if full {
            self.level.save(flush);
        } else {
            self.level.save_cut(&soulshale_game::level::inline_fork);
        }
    }
}
