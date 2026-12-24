use crate::state::lightning::{Bolt, StrikeInput};
use crate::state::{Entities, Level};
use soulshale_base::{ChunkPos, Vec3};
use soulshale_world::entity::EntityId;

pub(crate) trait LightningActions {
    fn lightning_alive(ents: &Entities, id: EntityId) -> bool;
    fn strike_at(level: &mut Level, pos: Vec3, bolt: Bolt) -> Option<EntityId>;
    fn lightning_spawn(level: &mut Level, pos: Vec3, visual_only: bool) -> EntityId;
    fn trap_strike(level: &Level, ents: &mut Entities, pos: Vec3) -> Option<EntityId>;
    fn tick_thunder(level: &mut Level, chunk: ChunkPos, input: StrikeInput) -> Option<EntityId>;
}
