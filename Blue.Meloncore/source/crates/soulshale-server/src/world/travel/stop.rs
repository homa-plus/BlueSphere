//! What a world finishes before it stops (`MinecraftServer.stopServer`), so nothing that is on
//! its way is lost with the stop.

use soulshale_base::ChunkPos;

use crate::global::Global;
use crate::world::ServerWorld;

impl ServerWorld {
    /// Stops the world. With `save`, the entities still waiting for the chunks of their
    /// destination are placed first (Vanilla teleports them in the tick they enter the portal),
    /// players waiting to leave stay, then the players leave like at a disconnect
    /// (`PlayerList.removeAll`: their crafting grid and cursor drop, they and their vehicle are
    /// saved) before the world saves.
    pub(crate) fn stop(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
        save: bool,
    ) {
        if save {
            self.leave_all(global, frame);
        }
        self.level.chunks.stop_generator();
        self.save(true, !save, true);
        if let Some(j) = global.world.level.writer().journal()
            && (!save || self.in_transit())
        {
            j.abort();
        }
    }

    /// The first half of a saving stop (`PlayerList.removeAll`): the waiting entities are
    /// placed and the waiting departures dropped (their players are still here), then every
    /// player of this world leaves like at a disconnect. A leave asks the other worlds to add
    /// the player's ender pearls there to its data
    /// ([`crate::players::WorldPlayers::add_pearls`]), so the server runs this in every world and
    /// lets those requests run before any world stops; a world that had already stopped would
    /// save the pearls in its chunks, apart from their owner. Leaves nobody to a later call.
    pub(crate) fn leave_all(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
    ) {
        self.place_waiting_arrivals(global);
        self.drop_travel();
        let players: Vec<_> = self
            .level
            .entities
            .all_players()
            .map(|(id, _)| id)
            .collect();
        for id in players {
            self.players.leave(&mut self.level, global, frame, id, None);
        }
    }

    /// Loads the chunks the waiting entities need now and places them.
    fn place_waiting_arrivals(&mut self, global: &Global) {
        let areas: Vec<(ChunkPos, i32)> = self
            .entity_arrivals
            .iter()
            .filter_map(|wait| wait.area)
            .map(|(center, radius, _)| (center, radius))
            .collect();
        for (center, radius) in areas {
            for x in center.x - radius..=center.x + radius {
                for z in center.z - radius..=center.z + radius {
                    self.level.load_chunk(ChunkPos::new(x, z));
                }
            }
        }
        self.place_arrivals(global, &std::sync::Arc::clone(&self.frame));
    }
}
