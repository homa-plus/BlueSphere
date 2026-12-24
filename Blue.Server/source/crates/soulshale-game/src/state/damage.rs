//! Damage types ([`soulshale_item::damage`]) and damage sources.

pub use soulshale_item::damage::*;

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockState;
use soulshale_world::entity::EntityId;

/// `DamageSource`: a type with the entities and position that cause it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DamageSource {
    pub kind: DamageKind,
    /// The responsible entity (`causingEntity`), e.g. the shooter.
    pub cause: Option<EntityId>,
    /// The entity that hit (`directEntity`), e.g. the arrow.
    pub direct: Option<EntityId>,
    /// `damageSourcePosition`.
    pub position: Option<Vec3>,
    /// The causing entity is a living entity other than a player (difficulty scaling).
    pub cause_is_mob: bool,
    /// Translation key of the causing entity's type, for death messages (`death.attack.mob`).
    pub cause_name: Option<&'static str>,
    /// `getSecondsToDisableBlocking` of the attacker's weapon (axes disable shields).
    pub disable_shield_seconds: f32,
    /// The direct entity is an arrow with a pierce level: blocking items do not stop it.
    pub piercing_arrow: bool,
    /// The motion of the projectile that hit, which the knockback follows
    /// (`Projectile.calculateHorizontalHurtKnockbackDirection`).
    pub projectile_motion: Option<Vec3>,
    /// The player responsible for the damage (`resolvePlayerResponsibleForDamage`): the
    /// causing player, or the owner of a tame wolf that caused it. Set by the callers that
    /// have the entities ([`crate::mob::combat::hurt`]).
    pub responsible_player: Option<EntityId>,
    /// The direct attacker overrides `blockedByItem` (hoglins, zoglins, ravagers): a block
    /// does not push the defender back generically; [`crate::mob::combat::hurt`] runs the
    /// attacker's own reaction afterwards.
    pub own_blocked_by_item: bool,
    /// The causing entity is a player in another world (a projectile's owner found by
    /// `getEntityInAnyDimension`); `cause` is then `None`.
    pub remote: Option<RemoteCause>,
    /// `isCreativePlayer`: the causing entity is a player in creative mode, whose damage the
    /// `Invulnerable` tag does not stop. Set by the callers that have the entities.
    pub cause_creative_player: bool,
    /// Paper's `eventEntityDamager`: the entity the plugins' damage event shows where Vanilla's
    /// source has no direct entity (lightning, an ender pearl, a wither skull or evoker fangs
    /// without an owner). Nothing else reads it.
    pub event_damager: Option<EntityId>,
    /// Paper's `eventBlockDamager`: the block the plugins' damage event names (cactus, lava, a
    /// conduit). Nothing else reads it.
    pub event_block: Option<DamagingBlock>,
}

/// The block that deals damage, for the plugins' damage event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamagingBlock {
    pub pos: BlockPos,
    /// What it was if it is gone when it hurts (Paper's `causingBlockSnapshot`: a bed or respawn
    /// anchor that exploded), else `None`.
    pub gone: Option<BlockState>,
}

/// A player in another world that caused damage: its UUID, world number and which player
/// object it is ([`crate::state::presence::life`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, soulshale_macros::CutTracked)]
pub struct RemoteCause {
    pub uuid: u128,
    pub world: u16,
    pub life: u64,
}

/// The entities behind a damage source as the enchantments of a hurt player see them, read
/// before the player is borrowed ([`crate::mob::attack::attackers`]).
#[derive(Clone, Copy, Debug)]
pub struct Attackers {
    pub cause: Option<soulshale_gamedata::predicate::EntityFacts>,
    pub direct: Option<soulshale_gamedata::predicate::EntityFacts>,
}

impl DamageSource {
    /// A source without entities (environment damage).
    pub fn of(kind: DamageKind) -> DamageSource {
        DamageSource {
            kind,
            cause: None,
            direct: None,
            position: None,
            cause_is_mob: false,
            cause_name: None,
            disable_shield_seconds: 0.0,
            piercing_arrow: false,
            projectile_motion: None,
            responsible_player: None,
            own_blocked_by_item: false,
            remote: None,
            cause_creative_player: false,
            event_damager: None,
            event_block: None,
        }
    }

    /// A source without entities, whose damage event names the block at `block`.
    pub fn of_block(kind: DamageKind, block: impl Into<Option<BlockPos>>) -> DamageSource {
        DamageSource {
            event_block: block.into().map(|pos| DamagingBlock { pos, gone: None }),
            ..DamageSource::of(kind)
        }
    }

    /// The damage of the bed or respawn anchor `block` that exploded, as it was
    /// (`badRespawnPointExplosion`).
    pub fn of_exploded(kind: DamageKind, block: Option<(BlockPos, BlockState)>) -> DamageSource {
        DamageSource {
            event_block: block.map(|(pos, state)| DamagingBlock {
                pos,
                gone: Some(state),
            }),
            ..DamageSource::of(kind)
        }
    }

    /// A source without entities for the game, whose damage event shows `damager`.
    pub fn shown_by(kind: DamageKind, damager: EntityId) -> DamageSource {
        DamageSource {
            event_damager: Some(damager),
            ..DamageSource::of(kind)
        }
    }

    /// The direct entity as the plugins' damage event shows it.
    pub fn event_direct(&self) -> Option<EntityId> {
        self.event_damager.or(self.direct)
    }

    /// `isDirect`: the causing entity is the direct one; also without any entity.
    pub fn is_direct(&self) -> bool {
        self.cause == self.direct
    }

    /// The horizontal direction towards the attacker for the default knockback
    /// (`hurtServer`): against the projectile's motion, else towards the source position.
    pub fn knockback_direction(&self, target: Vec3) -> (f64, f64) {
        if let Some(m) = self.projectile_motion {
            (-m.x, -m.z)
        } else {
            self.position
                .map_or((0.0, 0.0), |p| (p.x - target.x, p.z - target.z))
        }
    }

    /// `scalesWithDifficulty` for sources without a causing entity.
    pub fn scales_with_difficulty(
        &self,
        types: &DamageTypes,
        cause_is_living_non_player: bool,
    ) -> bool {
        match types.get(self.kind).scaling {
            Scaling::Never => false,
            Scaling::WhenCausedByLivingNonPlayer => cause_is_living_non_player,
            Scaling::Always => true,
        }
    }
}
