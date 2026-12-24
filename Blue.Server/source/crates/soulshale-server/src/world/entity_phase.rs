//! The entry of a world's entity phase.

use super::ServerWorld;
use crate::global::Global;

impl ServerWorld {
    /// The game events and block contacts of the players' ticks, then the level events,
    /// sounds and particles they made: Vanilla sends those in the connection tick, after this
    /// tick's broadcast.
    pub(super) fn after_player_ticks(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
    ) {
        self.post_player_game_events();
        crate::world_updates::WorldUpdates::send_events(&mut self.level, global, frame, self.id);
    }

    /// The damage and the blocks of an explosion made outside the entity tick (a bed or respawn
    /// anchor a player clicked), which wait for the mob systems
    /// ([`soulshale_game::level::Level::explosion_waits`]).
    pub(super) fn settle_explosion(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
    ) {
        if self.level.explosion_waits() {
            self.mobs.after_explosion(
                &mut self.level,
                &mut self.survival,
                global,
                frame,
                &self.dimension,
            );
        }
    }

    /// `entityTickList.forEach(tickNonPassenger)`: every entity in tick order, the players'
    /// `ServerPlayer.tick` at their places ([`crate::players::PlayerWalk`]).
    pub(super) fn tick_entities(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
    ) {
        self.settle_explosion(global, frame);
        self.mobs.tick_dragon_fight(
            &mut self.level,
            &mut self.survival,
            global,
            frame,
            &self.dimension,
        );
        let items = crate::mobs::ItemTick {
            settings: crate::blocks::ItemSettings {
                lifetime: i16::try_from(self.rules.items.despawn_ticks).unwrap_or(i16::MAX),
                merge_radius: self.rules.items.merge_radius,
                idle_interval: self.rules.items.idle_interval,
            },
        };
        let players = self.players.walk(global, &self.dimension, &self.level);
        self.mobs.tick_entities(
            &mut self.level,
            &mut self.survival,
            global,
            frame,
            &self.dimension,
            items,
            &players,
        );
    }
}
