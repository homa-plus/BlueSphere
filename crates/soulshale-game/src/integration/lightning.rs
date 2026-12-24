use crate::actions::{Game, LightningActions};
use crate::lightning::Bolt;
use crate::seeds::Seeds;
use crate::state::lightning::StrikeInput;
use crate::state::{Entities, Level};
use soulshale_base::{ChunkPos, Vec3};
use soulshale_world::entity::{EntityId, NetworkIds};

impl LightningActions for Game {
    #[inline(always)]
    fn lightning_alive(ents: &Entities, id: EntityId) -> bool {
        crate::lightning::alive(ents, id)
    }
    #[inline(always)]
    fn strike_at(level: &mut Level, pos: Vec3, bolt: Bolt) -> Option<EntityId> {
        crate::lightning::strike_at(level, pos, bolt).ok()
    }
    #[inline(always)]
    fn lightning_spawn(level: &mut Level, pos: Vec3, visual_only: bool) -> EntityId {
        crate::lightning::spawn(level, pos, visual_only)
    }
    #[inline(always)]
    fn spawn_in(
        seeds: &Seeds,
        ents: &mut Entities,
        network_ids: &NetworkIds,
        pos: Vec3,
        visual_only: bool,
    ) -> EntityId {
        crate::lightning::spawn_in(seeds, ents, network_ids, pos, visual_only)
    }
    #[inline(always)]
    fn tick_thunder(level: &mut Level, chunk: ChunkPos, input: StrikeInput) -> Option<EntityId> {
        crate::lightning::tick_thunder(level, chunk, input)
    }
}
