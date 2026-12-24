//! The Vanilla class of every goal and the key Paper names it by (`GoalKey`): the one table for
//! plugins and for the parity traces.

use super::{Goal, MeleeKind};
use crate::mob::MobData;
use crate::mob::fam::companion::horse::is_trap;
use crate::mob::fam::illager::spellcaster::spell;
use crate::mob_kind::Kind;
use crate::state::mob::boss::{guardian::GuardianGoal, wither::WitherGoal};
use crate::state::mob::common::CommonGoal;
use crate::state::mob::fam::mount::ghast::GhastGoal;
use crate::state::mob::fam::village::trader;
use crate::state::mob::fam::{
    FamGoal, brainy, companion, illager, mount, undead, village, wildlife,
};
use crate::state::mob::movement::{MoveGoal, RemoveSounds, WanderMode};

/// A goal class of Vanilla.
#[derive(Debug, PartialEq, Eq)]
pub struct GoalClass {
    /// Its simple name (`MeleeAttackGoal`); of an anonymous class the one it extends.
    pub name: &'static str,
    /// The path of its key on Paper (`melee_attack`): the name in snake case without
    /// `TargetGoal` or `Goal`, after the mob it is made for if only that mob has it.
    pub path: &'static str,
}

impl GoalClass {
    /// Its key on Paper (`minecraft:melee_attack`).
    pub fn key(&self) -> String {
        soulshale_data::ident::qualify(self.path).into()
    }

    /// Whether a plugin means this class by `key`: Paper's key or the class name in snake case
    /// without `Goal` (`minecraft:hurt_by_target`), if that is no other class's key.
    pub(super) fn is(&self, key: &str) -> bool {
        key.strip_prefix("minecraft:").is_some_and(|path| {
            self.path == path || self.is_named(path) && ALL.iter().all(|c| c.path != path)
        })
    }

    /// Whether `snake` is the class name in snake case without `Goal`.
    fn is_named(&self, snake: &str) -> bool {
        let name = self.name.strip_suffix("Goal").unwrap_or(self.name);
        let mut left = snake.chars();
        for (i, c) in name.chars().enumerate() {
            if c.is_ascii_uppercase() && i > 0 && left.next() != Some('_') {
                return false;
            }
            if left.next() != Some(c.to_ascii_lowercase()) {
                return false;
            }
        }
        left.next().is_none()
    }
}

macro_rules! classes {
    ($($id:ident: $name:literal => $path:literal,)*) => {
        $(const $id: &GoalClass = &GoalClass { name: $name, path: $path };)*

        /// Every class a goal can have.
        pub const ALL: &[&GoalClass] = &[$($id,)*];
    };
}

classes! {
    AVOID_ENTITY: "AvoidEntityGoal" => "avoid_entity",
    BEE_ATTACK: "BeeAttackGoal" => "bee_attack",
    BEE_BECOME_ANGRY_TARGET: "BeeBecomeAngryTargetGoal" => "bee_become_angry",
    BEE_ENTER_HIVE: "BeeEnterHiveGoal" => "bee_enter_hive",
    BEE_GO_TO_HIVE: "BeeGoToHiveGoal" => "bee_go_to_hive",
    BEE_GO_TO_KNOWN_FLOWER: "BeeGoToKnownFlowerGoal" => "bee_go_to_known_flower",
    BEE_GROW_CROP: "BeeGrowCropGoal" => "bee_grow_crop",
    BEE_HURT_BY_OTHER: "BeeHurtByOtherGoal" => "bee_hurt_by_other",
    BEE_LOCATE_HIVE: "BeeLocateHiveGoal" => "bee_locate_hive",
    BEE_POLLINATE: "BeePollinateGoal" => "bee_pollinate",
    BEE_WANDER: "BeeWanderGoal" => "bee_wander",
    BEG: "BegGoal" => "wolf_beg",
    BLAZE_ATTACK: "BlazeAttackGoal" => "blaze_attack",
    BREAK_DOOR: "BreakDoorGoal" => "break_door",
    BREATH_AIR: "BreathAirGoal" => "breath_air",
    BREED: "BreedGoal" => "breed",
    CAT_AVOID_ENTITY: "CatAvoidEntityGoal" => "cat_avoid_entity",
    CAT_LIE_ON_BLOCK: "CatLieOnBlockGoal" => "cat_lie_on_block",
    CAT_RELAX_ON_OWNER: "CatRelaxOnOwnerGoal" => "cat_relax_on_owner",
    CAT_SIT_ON_BLOCK: "CatSitOnBlockGoal" => "cat_sit_on_block",
    CAT_TEMPT: "CatTemptGoal" => "cat_tempt",
    CLIMB_ON_TOP_OF_POWDER_SNOW: "ClimbOnTopOfPowderSnowGoal" => "climb_on_top_of_powder_snow",
    CUBE_MOB_ATTACK: "CubeMobAttackGoal" => "cube_mob_attack",
    CUBE_MOB_FLOAT: "CubeMobFloatGoal" => "cube_mob_float",
    CUBE_MOB_KEEP_ON_JUMPING: "CubeMobKeepOnJumpingGoal" => "cube_mob_keep_on_jumping",
    CUBE_MOB_RANDOM_DIRECTION: "CubeMobRandomDirectionGoal" => "cube_mob_random_direction",
    DEFEND_TRUSTED_TARGET: "DefendTrustedTargetGoal" => "fox_defend_trusted",
    DEFEND_VILLAGE_TARGET: "DefendVillageTargetGoal" => "iron_golem_defend_village",
    DOLPHIN_JUMP: "DolphinJumpGoal" => "dolphin_jump",
    DOLPHIN_SWIM_TO_TREASURE: "DolphinSwimToTreasureGoal" => "dolphin_swim_to_treasure",
    DOLPHIN_SWIM_WITH_PLAYER: "DolphinSwimWithPlayerGoal" => "dolphin_swim_with_player",
    DROWNED_ATTACK: "DrownedAttackGoal" => "drowned_attack",
    DROWNED_GO_TO_BEACH: "DrownedGoToBeachGoal" => "drowned_go_to_beach",
    DROWNED_GO_TO_WATER: "DrownedGoToWaterGoal" => "drowned_go_to_water",
    DROWNED_SWIM_UP: "DrownedSwimUpGoal" => "drowned_swim_up",
    DROWNED_TRIDENT_ATTACK: "DrownedTridentAttackGoal" => "drowned_trident_attack",
    EAT_BLOCK: "EatBlockGoal" => "eat_block",
    ENDERMAN_FREEZE_WHEN_LOOKED_AT: "EndermanFreezeWhenLookedAt" => "enderman_freeze_when_looked_at",
    ENDERMAN_LEAVE_BLOCK: "EndermanLeaveBlockGoal" => "enderman_leave_block",
    ENDERMAN_LOOK_FOR_PLAYER: "EndermanLookForPlayerGoal" => "enderman_look_for_player",
    ENDERMAN_TAKE_BLOCK: "EndermanTakeBlockGoal" => "enderman_take_block",
    EVOKER_ATTACK_SPELL: "EvokerAttackSpellGoal" => "evoker_attack_spell",
    EVOKER_CASTING_SPELL: "EvokerCastingSpellGoal" => "evoker_casting_spell",
    EVOKER_SUMMON_SPELL: "EvokerSummonSpellGoal" => "evoker_summon_spell",
    EVOKER_WOLOLO_SPELL: "EvokerWololoSpellGoal" => "evoker_wololo_spell",
    FACEPLANT: "FaceplantGoal" => "fox_faceplant",
    FISH_SWIM: "FishSwimGoal" => "fish_swim",
    FLEE_SUN: "FleeSunGoal" => "flee_sun",
    FLOAT: "FloatGoal" => "float",
    FOLLOW_FLOCK_LEADER: "FollowFlockLeaderGoal" => "schoolable_fish_follow_flock_leader",
    FOLLOW_MOB: "FollowMobGoal" => "follow_mob",
    FOLLOW_OWNER: "FollowOwnerGoal" => "follow_owner",
    FOLLOW_PARENT: "FollowParentGoal" => "follow_parent",
    FOLLOW_PLAYER_RIDDEN_ENTITY: "FollowPlayerRiddenEntityGoal" => "follow_player_ridden_entity",
    FOR_NON_PATHFINDERS: "ForNonPathfinders" => "tempt_for_non_pathfinders",
    FOX_BREED: "FoxBreedGoal" => "fox_breed",
    FOX_EAT_BERRIES: "FoxEatBerriesGoal" => "fox_eat_berries",
    FOX_FLOAT: "FoxFloatGoal" => "fox_float",
    FOX_FOLLOW_PARENT: "FoxFollowParentGoal" => "fox_follow_parent",
    FOX_LOOK_AT_PLAYER: "FoxLookAtPlayerGoal" => "fox_look_at_player",
    FOX_MELEE_ATTACK: "FoxMeleeAttackGoal" => "fox_melee_attack",
    FOX_PANIC: "FoxPanicGoal" => "fox_panic",
    FOX_POUNCE: "FoxPounceGoal" => "fox_pounce",
    FOX_SEARCH_FOR_ITEMS: "FoxSearchForItemsGoal" => "fox_search_for_items",
    FOX_STROLL_THROUGH_VILLAGE: "FoxStrollThroughVillageGoal" => "fox_stroll_through_village",
    GHAST_LOOK: "GhastLookGoal" => "ghast_look",
    GHAST_SHOOT_FIREBALL: "GhastShootFireballGoal" => "ghast_shoot_fireball",
    GOLEM_RANDOM_STROLL_IN_VILLAGE: "GolemRandomStrollInVillageGoal" => "golem_random_stroll_in_village",
    GUARDIAN_ATTACK: "GuardianAttackGoal" => "guardian_attack",
    HAPPY_GHAST_FLOAT: "HappyGhastFloatGoal" => "happy_ghast_float",
    HOLD_GROUND_ATTACK: "HoldGroundAttackGoal" => "illager_hold_ground_attack",
    HURT_BY_TARGET: "HurtByTargetGoal" => "hurt_by",
    ILLUSIONER_BLINDNESS_SPELL: "IllusionerBlindnessSpellGoal" => "illusioner_blindness_spell",
    ILLUSIONER_MIRROR_SPELL: "IllusionerMirrorSpellGoal" => "illusioner_mirror_spell",
    INTERACT: "InteractGoal" => "interact",
    LAND_ON_OWNERS_SHOULDER: "LandOnOwnersShoulderGoal" => "parrot_land_on_owners_shoulder",
    LEAP_AT_TARGET: "LeapAtTargetGoal" => "leap_at",
    LLAMA_ATTACK_WOLF: "LlamaAttackWolfGoal" => "llama_attack_wolf",
    LLAMA_FOLLOW_CARAVAN: "LlamaFollowCaravanGoal" => "llama_follow_caravan",
    LLAMA_HURT_BY_TARGET: "LlamaHurtByTargetGoal" => "llama_hurt_by",
    LONG_DISTANCE_PATROL: "LongDistancePatrolGoal" => "raider_long_distance_patrol",
    LOOK_AT_PLAYER: "LookAtPlayerGoal" => "look_at_player",
    LOOK_AT_TRADING_PLAYER: "LookAtTradingPlayerGoal" => "villager_look_at_trading_player",
    MELEE_ATTACK: "MeleeAttackGoal" => "melee_attack",
    MOUNT_PANIC: "MountPanicGoal" => "horse_mount_panic",
    MOVE_BACK_TO_VILLAGE: "MoveBackToVillageGoal" => "move_back_to_village",
    MOVE_THROUGH_VILLAGE: "MoveThroughVillageGoal" => "move_through_village",
    MOVE_TO_ITEM: "MoveToItemGoal" => "dolphin_move_to_item",
    MOVE_TOWARDS_RESTRICTION: "MoveTowardsRestrictionGoal" => "move_towards_restriction",
    MOVE_TOWARDS_TARGET: "MoveTowardsTargetGoal" => "move_towards",
    NEAREST_ATTACKABLE_TARGET: "NearestAttackableTargetGoal" => "nearest_attackable",
    NEAREST_ATTACKABLE_WITCH_TARGET: "NearestAttackableWitchTargetGoal" => "raider_nearest_attackable_witch",
    NEAREST_HEALABLE_RAIDER_TARGET: "NearestHealableRaiderTargetGoal" => "raider_nearest_healable_raider",
    NON_TAME_RANDOM_TARGET: "NonTameRandomTargetGoal" => "non_tame_random",
    OBTAIN_RAID_LEADER_BANNER: "ObtainRaidLeaderBannerGoal" => "raider_obtain_raid_leader_banner",
    OCELOT_ATTACK: "OcelotAttackGoal" => "ocelot_attack",
    OCELOT_AVOID_ENTITY: "OcelotAvoidEntityGoal" => "ocelot_avoid_entity",
    OCELOT_TEMPT: "OcelotTemptGoal" => "ocelot_tempt",
    OFFER_FLOWER: "OfferFlowerGoal" => "iron_golem_offer_flower",
    OPEN_DOOR: "OpenDoorGoal" => "open_door",
    OWNER_HURT_BY_TARGET: "OwnerHurtByTargetGoal" => "owner_hurt_by",
    OWNER_HURT_TARGET: "OwnerHurtTargetGoal" => "owner_hurt",
    PANDA_ATTACK: "PandaAttackGoal" => "panda_attack",
    PANDA_AVOID: "PandaAvoidGoal" => "panda_avoid",
    PANDA_BREED: "PandaBreedGoal" => "panda_breed",
    PANDA_HURT_BY_TARGET: "PandaHurtByTargetGoal" => "panda_hurt_by",
    PANDA_LIE_ON_BACK: "PandaLieOnBackGoal" => "panda_lie_on_back",
    PANDA_LOOK_AT_PLAYER: "PandaLookAtPlayerGoal" => "panda_look_at_player",
    PANDA_PANIC: "PandaPanicGoal" => "panda_panic",
    PANDA_ROLL: "PandaRollGoal" => "panda_roll",
    PANDA_SIT: "PandaSitGoal" => "panda_sit",
    PANDA_SNEEZE: "PandaSneezeGoal" => "panda_sneeze",
    PANIC: "PanicGoal" => "panic",
    PARROT_WANDER: "ParrotWanderGoal" => "parrot_wander",
    PATHFIND_TO_RAID: "PathfindToRaidGoal" => "raider_pathfind_to_raid",
    PERCH_AND_SEARCH: "PerchAndSearchGoal" => "fox_perch_and_search",
    PHANTOM_ATTACK_PLAYER_TARGET: "PhantomAttackPlayerTargetGoal" => "phantom_attack_player",
    PHANTOM_ATTACK_STRATEGY: "PhantomAttackStrategyGoal" => "phantom_attack_strategy",
    PHANTOM_CIRCLE_AROUND_ANCHOR: "PhantomCircleAroundAnchorGoal" => "phantom_circle_around_anchor",
    PHANTOM_SWEEP_ATTACK: "PhantomSweepAttackGoal" => "phantom_sweep_attack",
    PLAY_WITH_ITEMS: "PlayWithItemsGoal" => "dolphin_play_with_items",
    POLAR_BEAR_ATTACK_PLAYERS: "PolarBearAttackPlayersGoal" => "polar_bear_attack_players",
    POLAR_BEAR_HURT_BY_TARGET: "PolarBearHurtByTargetGoal" => "polar_bear_hurt_by",
    POLAR_BEAR_MELEE_ATTACK: "PolarBearMeleeAttackGoal" => "polar_bear_melee_attack",
    PUFFERFISH_PUFF: "PufferfishPuffGoal" => "pufferfish_puff",
    RABBIT_AVOID_ENTITY: "RabbitAvoidEntityGoal" => "rabbit_avoid_entity",
    RABBIT_PANIC: "RabbitPanicGoal" => "rabbit_panic",
    RAID_GARDEN: "RaidGardenGoal" => "rabbit_raid_garden",
    RAIDER_CELEBRATION: "RaiderCelebration" => "raider_celebration",
    RAIDER_MOVE_THROUGH_VILLAGE: "RaiderMoveThroughVillageGoal" => "raider_move_through_village",
    RAIDER_OPEN_DOOR: "RaiderOpenDoorGoal" => "raider_open_door",
    RANDOM_FLOAT_AROUND: "RandomFloatAroundGoal" => "random_float_around",
    RANDOM_LOOK_AROUND: "RandomLookAroundGoal" => "random_look_around",
    RANDOM_STAND: "RandomStandGoal" => "horse_random_stand",
    RANDOM_STROLL: "RandomStrollGoal" => "random_stroll",
    RANDOM_SWIMMING: "RandomSwimmingGoal" => "random_swimming",
    RANGED_ATTACK: "RangedAttackGoal" => "ranged_attack",
    RANGED_BOW_ATTACK: "RangedBowAttackGoal" => "ranged_bow_attack",
    RANGED_CROSSBOW_ATTACK: "RangedCrossbowAttackGoal" => "ranged_crossbow_attack",
    RANGED_ZOMBIE_MELEE_ATTACK: "RangedZombieMeleeAttackGoal" => "zombie_ranged_zombie_melee_attack",
    RANGED_ZOMBIE_RANGED_ATTACK: "RangedZombieRangedAttackGoal" => "ranged_zombie_ranged_attack",
    REMOVE_BLOCK: "RemoveBlockGoal" => "remove_block",
    RESET_UNIVERSAL_ANGER_TARGET: "ResetUniversalAngerTargetGoal" => "reset_universal_anger",
    RESTRICT_SUN: "RestrictSunGoal" => "restrict_sun",
    RUN_AROUND_LIKE_CRAZY: "RunAroundLikeCrazyGoal" => "horse_run_around_like_crazy",
    SEEK_SHELTER: "SeekShelterGoal" => "fox_seek_shelter",
    SHULKER_ATTACK: "ShulkerAttackGoal" => "shulker_attack",
    SHULKER_DEFENSE_ATTACK: "ShulkerDefenseAttackGoal" => "shulker_defense_attack",
    SHULKER_NEAREST_ATTACK: "ShulkerNearestAttackGoal" => "shulker_nearest_attack",
    SHULKER_PEEK: "ShulkerPeekGoal" => "shulker_peek",
    SILVERFISH_MERGE_WITH_STONE: "SilverfishMergeWithStoneGoal" => "silverfish_merge_with_stone",
    SILVERFISH_WAKE_UP_FRIENDS: "SilverfishWakeUpFriendsGoal" => "silverfish_wake_up_friends",
    SIT_WHEN_ORDERED_TO: "SitWhenOrderedToGoal" => "sit_when_ordered_to",
    SKELETON_MELEE: "MeleeAttackGoal" => "skeleton_melee",
    SKELETON_TRAP: "SkeletonTrapGoal" => "skeleton_horse_skeleton_trap",
    SLEEP: "SleepGoal" => "fox_sleep",
    SPEAR_USE: "SpearUseGoal" => "spear_use",
    SPELLCASTER_CASTING_SPELL: "SpellcasterCastingSpellGoal" => "spellcaster_casting_spell",
    SPIDER_ATTACK: "SpiderAttackGoal" => "spider_attack",
    SPIDER_TARGET: "SpiderTargetGoal" => "spider",
    SQUID_FLEE: "SquidFleeGoal" => "squid_flee",
    SQUID_RANDOM_MOVEMENT: "SquidRandomMovementGoal" => "squid_random_movement",
    STALK_PREY: "StalkPreyGoal" => "fox_stalk_prey",
    STRIDER_GO_TO_LAVA: "StriderGoToLavaGoal" => "strider_go_to_lava",
    SULFUR_CUBE_SEARCH_FOR_ITEMS: "SulfurCubeSearchForItemsGoal" => "sulfur_cube_search_for_items",
    SULFUR_CUBE_TEMPT: "SulfurCubeTemptGoal" => "sulfur_cube_tempt",
    SWELL: "SwellGoal" => "creeper_swell",
    TAMABLE_ANIMAL_PANIC: "TamableAnimalPanicGoal" => "tamable_animal_panic",
    TEMPT: "TemptGoal" => "tempt",
    TRADE_WITH_PLAYER: "TradeWithPlayerGoal" => "villager_trade_with_player",
    TRADER_LLAMA_DEFEND_WANDERING_TRADER: "TraderLlamaDefendWanderingTraderGoal" => "trader_llama_defend_wandering_trader",
    TRY_FIND_LIQUID: "TryFindLiquidGoal" => "try_find_liquid",
    TURTLE_BREED: "TurtleBreedGoal" => "turtle_breed",
    TURTLE_GO_HOME: "TurtleGoHomeGoal" => "turtle_go_home",
    TURTLE_GO_TO_WATER: "TurtleGoToWaterGoal" => "turtle_go_to_water",
    TURTLE_LAY_EGG: "TurtleLayEggGoal" => "turtle_lay_egg",
    TURTLE_PANIC: "TurtlePanicGoal" => "turtle_panic",
    TURTLE_RANDOM_STROLL: "TurtleRandomStrollGoal" => "turtle_random_stroll",
    TURTLE_TRAVEL: "TurtleTravelGoal" => "turtle_travel",
    USE_ITEM: "UseItemGoal" => "use_item",
    VALIDATE_FLOWER: "ValidateFlowerGoal" => "bee_validate_flower",
    VALIDATE_HIVE: "ValidateHiveGoal" => "bee_validate_hive",
    VEX_CHARGE_ATTACK: "VexChargeAttackGoal" => "vex_charge_attack",
    VEX_COPY_OWNER_TARGET: "VexCopyOwnerTargetGoal" => "vex_copy_owner",
    VEX_RANDOM_MOVE: "VexRandomMoveGoal" => "vex_random_move",
    VINDICATOR_BREAK_DOOR: "VindicatorBreakDoorGoal" => "vindicator_break_door",
    VINDICATOR_JOHNNY_ATTACK: "VindicatorJohnnyAttackGoal" => "vindicator_johnny_attack",
    WANDER_TO_POSITION: "WanderToPositionGoal" => "wandering_trader_wander_to_position",
    WATER_AVOIDING_RANDOM_FLYING: "WaterAvoidingRandomFlyingGoal" => "water_avoiding_random_flying",
    WATER_AVOIDING_RANDOM_STROLL: "WaterAvoidingRandomStrollGoal" => "water_avoiding_random_stroll",
    WITHER_DO_NOTHING: "WitherDoNothingGoal" => "wither_do_nothing",
    WOLF_AVOID_ENTITY: "WolfAvoidEntityGoal" => "wolf_avoid_entity",
    ZOMBIE_ATTACK: "ZombieAttackGoal" => "zombie_attack",
    ZOMBIE_ATTACK_TURTLE_EGG: "ZombieAttackTurtleEggGoal" => "zombie_attack_turtle_egg",
}

/// The class of a goal of a mob; `None` for one Vanilla does not have there now: the
/// placeholders that never run (`Idle`) and the trap of a skeleton horse that is none. No arm
/// may stand for goals still to come: a new goal needs its class here.
pub fn class_of(mob: &MobData, goal: &Goal) -> Option<&'static GoalClass> {
    let kind = mob.kind;
    Some(match goal {
        Goal::Float => FLOAT,
        Goal::Panic { .. } => match kind {
            Kind::Horse | Kind::Donkey | Kind::Mule => MOUNT_PANIC,
            _ => PANIC,
        },
        Goal::Stroll { .. } => WATER_AVOIDING_RANDOM_STROLL,
        Goal::LookAtPlayer { .. } => match kind {
            Kind::Fox => FOX_LOOK_AT_PLAYER,
            Kind::Panda => PANDA_LOOK_AT_PLAYER,
            _ => LOOK_AT_PLAYER,
        },
        Goal::RandomLook { .. } => RANDOM_LOOK_AROUND,
        Goal::Melee { kind: melee, .. } => match (kind, melee) {
            (Kind::Bee, _) => BEE_ATTACK,
            (Kind::Panda, _) => PANDA_ATTACK,
            (Kind::Fox, _) => FOX_MELEE_ATTACK,
            (Kind::PolarBear, _) => POLAR_BEAR_MELEE_ATTACK,
            (Kind::Frostbite, _) => RANGED_ZOMBIE_MELEE_ATTACK,
            (_, MeleeKind::Plain) => MELEE_ATTACK,
            (_, MeleeKind::Zombie) => ZOMBIE_ATTACK,
            (_, MeleeKind::Spider) => SPIDER_ATTACK,
        },
        Goal::Swell => SWELL,
        Goal::Leap { .. } => LEAP_AT_TARGET,
        Goal::FleeSun { .. } => FLEE_SUN,
        Goal::RestrictSun => RESTRICT_SUN,
        Goal::Bow { .. } => RANGED_BOW_ATTACK,
        Goal::EatBlock { .. } => EAT_BLOCK,
        Goal::FollowParent { .. } => match kind {
            Kind::Fox => FOX_FOLLOW_PARENT,
            _ => FOLLOW_PARENT,
        },
        Goal::NearestTarget { spider: true, .. } => SPIDER_TARGET,
        Goal::NearestTarget { .. } => NEAREST_ATTACKABLE_TARGET,
        Goal::HurtBy { .. } => match kind {
            Kind::Bee => BEE_HURT_BY_OTHER,
            Kind::Panda => PANDA_HURT_BY_TARGET,
            Kind::PolarBear => POLAR_BEAR_HURT_BY_TARGET,
            Kind::Llama | Kind::TraderLlama => LLAMA_HURT_BY_TARGET,
            _ => HURT_BY_TARGET,
        },
        Goal::EndermanFreeze { .. } => ENDERMAN_FREEZE_WHEN_LOOKED_AT,
        Goal::EndermanStare { .. } => ENDERMAN_LOOK_FOR_PLAYER,
        Goal::Breed { .. } => match kind {
            Kind::Panda => PANDA_BREED,
            Kind::Fox => FOX_BREED,
            _ => BREED,
        },
        Goal::Tempt { .. } => TEMPT,
        Goal::SitWhenOrdered => SIT_WHEN_ORDERED_TO,
        Goal::EndermanLeaveBlock => ENDERMAN_LEAVE_BLOCK,
        Goal::EndermanTakeBlock => ENDERMAN_TAKE_BLOCK,
        Goal::FollowOwner { .. } => FOLLOW_OWNER,
        Goal::OwnerHurtBy { .. } => OWNER_HURT_BY_TARGET,
        Goal::OwnerHurt { .. } => OWNER_HURT_TARGET,
        Goal::Common(CommonGoal::NearestAttackable { .. }) if kind == Kind::Bee => {
            BEE_BECOME_ANGRY_TARGET
        }
        Goal::Common(g) => common(g),
        Goal::Fam(g) => return family(mob, g),
        Goal::Guardian(g) => match g {
            GuardianGoal::Attack { .. } => GUARDIAN_ATTACK,
            GuardianGoal::MoveTowardsRestriction { .. } => MOVE_TOWARDS_RESTRICTION,
            GuardianGoal::Stroll { .. } => RANDOM_STROLL,
            GuardianGoal::LookAtGuardian { .. } => LOOK_AT_PLAYER,
            GuardianGoal::Target { .. } => NEAREST_ATTACKABLE_TARGET,
        },
        Goal::Wither(g) => match g {
            WitherGoal::DoNothing => WITHER_DO_NOTHING,
            WitherGoal::RangedAttack { .. } => RANGED_ATTACK,
            WitherGoal::RandomFly { .. } => WATER_AVOIDING_RANDOM_FLYING,
            WitherGoal::NearestLiving { .. } => NEAREST_ATTACKABLE_TARGET,
        },
    })
}

/// The class of a goal many families share.
fn common(goal: &CommonGoal) -> &'static GoalClass {
    match goal {
        CommonGoal::NearestAttackable { .. } => NEAREST_ATTACKABLE_TARGET,
        CommonGoal::Avoid { .. } => AVOID_ENTITY,
        CommonGoal::Ranged { .. } => RANGED_ATTACK,
        CommonGoal::MoveTowardsRestriction { .. } => MOVE_TOWARDS_RESTRICTION,
        CommonGoal::ResetUniversalAnger { .. } => RESET_UNIVERSAL_ANGER_TARGET,
        CommonGoal::Move(g) => match g {
            MoveGoal::Wander { mode, .. } => match mode {
                WanderMode::Stroll => RANDOM_STROLL,
                WanderMode::Swim => RANDOM_SWIMMING,
                WanderMode::Fly => WATER_AVOIDING_RANDOM_FLYING,
            },
            MoveGoal::TryFindLiquid { .. } => TRY_FIND_LIQUID,
            MoveGoal::BreathAir => BREATH_AIR,
            MoveGoal::ClimbOnTopOfPowderSnow => CLIMB_ON_TOP_OF_POWDER_SNOW,
            MoveGoal::OpenDoor { .. } => OPEN_DOOR,
            MoveGoal::BreakDoor { .. } => BREAK_DOOR,
            MoveGoal::RemoveBlock { sounds, .. } => match sounds {
                RemoveSounds::ZombieEgg => ZOMBIE_ATTACK_TURTLE_EGG,
                RemoveSounds::None => REMOVE_BLOCK,
            },
        },
    }
}

/// The class of a family's goal.
fn family(mob: &MobData, goal: &FamGoal) -> Option<&'static GoalClass> {
    match goal {
        FamGoal::Undead(g) => undead(g),
        FamGoal::Illager(g) => illager(mob.kind, g),
        FamGoal::Brainy(brainy::Goal::Idle) | FamGoal::Mount(mount::Goal::Idle) => None,
        FamGoal::Mount(mount::Goal::Ghast(g)) => Some(match g {
            GhastGoal::Float => HAPPY_GHAST_FLOAT,
            GhastGoal::Tempt { .. } => FOR_NON_PATHFINDERS,
            GhastGoal::RandomFloat => RANDOM_FLOAT_AROUND,
        }),
        FamGoal::Companion(g) => companion(mob, g),
        FamGoal::Wildlife(g) => wildlife(g),
        FamGoal::Village(village::Goal::Trader(g)) => Some(match g {
            trader::Goal::UseItem(_) => USE_ITEM,
            trader::Goal::TradeWithPlayer => TRADE_WITH_PLAYER,
            trader::Goal::LookAtTradingPlayer { .. } => LOOK_AT_TRADING_PLAYER,
            trader::Goal::WanderToPosition => WANDER_TO_POSITION,
            trader::Goal::LookAt { players: true, .. } => INTERACT,
            trader::Goal::LookAt { .. } => LOOK_AT_PLAYER,
        }),
    }
}

fn undead(goal: &undead::Goal) -> Option<&'static GoalClass> {
    use undead::Goal as G;
    Some(match goal {
        G::Idle => return None,
        G::DrownedMelee(_) => DROWNED_ATTACK,
        G::DrownedTrident(_) => DROWNED_TRIDENT_ATTACK,
        G::FrostbiteRanged(_) => RANGED_ZOMBIE_RANGED_ATTACK,
        G::DrownedGoToWater { .. } => DROWNED_GO_TO_WATER,
        G::DrownedGoToBeach(_) => DROWNED_GO_TO_BEACH,
        G::DrownedSwimUp { .. } => DROWNED_SWIM_UP,
        G::HurtByIgnoringDrowned(_) => HURT_BY_TARGET,
        G::SpearUse(_) => SPEAR_USE,
        G::MoveThroughVillage { .. } => MOVE_THROUGH_VILLAGE,
        G::SkeletonMelee(_) => SKELETON_MELEE,
        G::SpiderTarget(_) => SPIDER_TARGET,
        G::SilverfishWakeUpFriends => SILVERFISH_WAKE_UP_FRIENDS,
        G::SilverfishMergeWithStone { .. } => SILVERFISH_MERGE_WITH_STONE,
        G::CubeFloat => CUBE_MOB_FLOAT,
        G::CubeAttack { .. } => CUBE_MOB_ATTACK,
        G::CubeRandomDirection { .. } => CUBE_MOB_RANDOM_DIRECTION,
        G::CubeKeepOnJumping => CUBE_MOB_KEEP_ON_JUMPING,
        G::SulfurTempt { .. } => SULFUR_CUBE_TEMPT,
        G::SulfurCubeSearchForItems { .. } => SULFUR_CUBE_SEARCH_FOR_ITEMS,
        G::PhantomAttackStrategy { .. } => PHANTOM_ATTACK_STRATEGY,
        G::PhantomSweep { .. } => PHANTOM_SWEEP_ATTACK,
        G::PhantomCircle { .. } => PHANTOM_CIRCLE_AROUND_ANCHOR,
        G::PhantomTargetPlayer { .. } => PHANTOM_ATTACK_PLAYER_TARGET,
    })
}

fn illager(kind: Kind, goal: &illager::Goal) -> Option<&'static GoalClass> {
    use illager::{Gate, Goal as G};
    Some(match goal {
        G::Idle => return None,
        G::Patrol(_) => LONG_DISTANCE_PATROL,
        G::HoldGround { .. } => HOLD_GROUND_ATTACK,
        G::HurtBy(_) => HURT_BY_TARGET,
        G::LookAt(_) => LOOK_AT_PLAYER,
        G::Stroll(_) => RANDOM_STROLL,
        G::Locked(inner) => common(inner),
        G::Target { gate, .. } => match gate {
            Gate::WitchCanAttack => NEAREST_ATTACKABLE_WITCH_TARGET,
            Gate::Johnny => VINDICATOR_JOHNNY_ATTACK,
            Gate::NotPeaceful => SHULKER_NEAREST_ATTACK,
            Gate::InTeam => SHULKER_DEFENSE_ATTACK,
        },
        G::RaidDoor { breaker: true, .. } => VINDICATOR_BREAK_DOOR,
        G::RaidDoor { .. } => RAIDER_OPEN_DOOR,
        G::ObtainBanner { .. } => OBTAIN_RAID_LEADER_BANNER,
        G::PathfindToRaid { .. } => PATHFIND_TO_RAID,
        G::MoveThroughVillage(_) => RAIDER_MOVE_THROUGH_VILLAGE,
        G::Celebration => RAIDER_CELEBRATION,
        G::WitchHeal(_) => NEAREST_HEALABLE_RAIDER_TARGET,
        G::Crossbow(_) => RANGED_CROSSBOW_ATTACK,
        G::SpellCasting if kind == Kind::Evoker => EVOKER_CASTING_SPELL,
        G::SpellCasting => SPELLCASTER_CASTING_SPELL,
        G::Spell(s) => match s.spell {
            spell::SUMMON_VEX => EVOKER_SUMMON_SPELL,
            spell::FANGS => EVOKER_ATTACK_SPELL,
            spell::WOLOLO => EVOKER_WOLOLO_SPELL,
            spell::DISAPPEAR => ILLUSIONER_MIRROR_SPELL,
            spell::BLINDNESS => ILLUSIONER_BLINDNESS_SPELL,
            _ => return None,
        },
        G::VexCharge => VEX_CHARGE_ATTACK,
        G::VexRandomMove => VEX_RANDOM_MOVE,
        G::VexCopyOwner(_) => VEX_COPY_OWNER_TARGET,
        G::GhastFloat => RANDOM_FLOAT_AROUND,
        G::GhastLook => GHAST_LOOK,
        G::GhastShoot { .. } => GHAST_SHOOT_FIREBALL,
        G::BlazeAttack(_) => BLAZE_ATTACK,
        G::ShulkerAttack { .. } => SHULKER_ATTACK,
        G::ShulkerPeek { .. } => SHULKER_PEEK,
    })
}

fn companion(mob: &MobData, goal: &companion::Goal) -> Option<&'static GoalClass> {
    use companion::{Cond, Goal as G, feline, fox, horse, llama, panda, parrot};
    use companion::{polar_bear, rabbit, wolf};
    Some(match goal {
        G::Idle => return None,
        G::Guard(cond, inner) => match (inner, mob.kind, cond) {
            (CommonGoal::Avoid { .. }, Kind::Cat, _) => CAT_AVOID_ENTITY,
            (CommonGoal::Avoid { .. }, Kind::Ocelot, _) => OCELOT_AVOID_ENTITY,
            (CommonGoal::NearestAttackable { .. }, _, Cond::NotTame) => NON_TAME_RANDOM_TARGET,
            _ => common(inner),
        },
        G::TamePanic { .. } => TAMABLE_ANIMAL_PANIC,
        G::ClimbPowderSnow => CLIMB_ON_TOP_OF_POWDER_SNOW,
        G::Horse(g) => match g {
            horse::Goal::RunAround { .. } => RUN_AROUND_LIKE_CRAZY,
            horse::Goal::RandomStand { .. } => RANDOM_STAND,
            horse::Goal::SkeletonTrap if !is_trap(mob) => return None,
            horse::Goal::SkeletonTrap => SKELETON_TRAP,
        },
        G::Llama(g) => match g {
            llama::Goal::FollowCaravan { .. } => LLAMA_FOLLOW_CARAVAN,
            llama::Goal::AttackWolf { .. } => LLAMA_ATTACK_WOLF,
            llama::Goal::DefendTrader { .. } => TRADER_LLAMA_DEFEND_WANDERING_TRADER,
        },
        G::Wolf(g) => match g {
            wolf::Goal::AvoidLlama(_) => WOLF_AVOID_ENTITY,
            wolf::Goal::Beg { .. } => BEG,
        },
        G::Feline(g) => match g {
            feline::Goal::RelaxOnOwner { .. } => CAT_RELAX_ON_OWNER,
            feline::Goal::LieOnBlock(_) => CAT_LIE_ON_BLOCK,
            feline::Goal::SitOnBlock(_) => CAT_SIT_ON_BLOCK,
            feline::Goal::Attack { .. } => OCELOT_ATTACK,
            feline::Goal::CatTempt(_) => CAT_TEMPT,
            feline::Goal::OcelotTempt(_) => OCELOT_TEMPT,
        },
        G::Parrot(g) => match g {
            parrot::Goal::Wander { .. } => PARROT_WANDER,
            parrot::Goal::FollowMob { .. } => FOLLOW_MOB,
            parrot::Goal::LandOnShoulder { .. } => LAND_ON_OWNERS_SHOULDER,
        },
        G::Fox(g) => match g {
            fox::Goal::Float => FOX_FLOAT,
            fox::Goal::Faceplant { .. } => FACEPLANT,
            fox::Goal::Panic { .. } => FOX_PANIC,
            fox::Goal::Avoid(_) => AVOID_ENTITY,
            fox::Goal::StalkPrey => STALK_PREY,
            fox::Goal::Pounce => FOX_POUNCE,
            fox::Goal::SeekShelter { .. } => SEEK_SHELTER,
            fox::Goal::Sleep { .. } => SLEEP,
            fox::Goal::StrollThroughVillage { .. } => FOX_STROLL_THROUGH_VILLAGE,
            fox::Goal::EatBerries { .. } => FOX_EAT_BERRIES,
            fox::Goal::SearchForItems => FOX_SEARCH_FOR_ITEMS,
            fox::Goal::PerchAndSearch { .. } => PERCH_AND_SEARCH,
            fox::Goal::DefendTrusted { .. } => DEFEND_TRUSTED_TARGET,
        },
        G::Panda(g) => match g {
            panda::Goal::Panic { .. } => PANDA_PANIC,
            panda::Goal::Avoid(_) => PANDA_AVOID,
            panda::Goal::Sit { .. } => PANDA_SIT,
            panda::Goal::LieOnBack { .. } => PANDA_LIE_ON_BACK,
            panda::Goal::Sneeze => PANDA_SNEEZE,
            panda::Goal::Roll => PANDA_ROLL,
        },
        G::Bear(g) => match g {
            polar_bear::Goal::Panic { .. } => PANIC,
            polar_bear::Goal::AttackPlayers { .. } => POLAR_BEAR_ATTACK_PLAYERS,
        },
        G::Rabbit(g) => match g {
            rabbit::Goal::Panic { .. } => RABBIT_PANIC,
            rabbit::Goal::Avoid(_) => RABBIT_AVOID_ENTITY,
            rabbit::Goal::RaidGarden { .. } => RAID_GARDEN,
        },
    })
}

fn wildlife(goal: &wildlife::Goal) -> Option<&'static GoalClass> {
    use wildlife::Goal as G;
    Some(match goal {
        G::Idle => return None,
        G::Swim { fish: true, .. } => FISH_SWIM,
        G::Swim { .. } => RANDOM_SWIMMING,
        G::FollowFlockLeader { .. } => FOLLOW_FLOCK_LEADER,
        G::Puff => PUFFERFISH_PUFF,
        G::SquidRandomMovement => SQUID_RANDOM_MOVEMENT,
        G::SquidFlee { .. } => SQUID_FLEE,
        G::TryFindWater => TRY_FIND_LIQUID,
        G::BreathAir => BREATH_AIR,
        G::DolphinSwimToTreasure { .. } => DOLPHIN_SWIM_TO_TREASURE,
        G::DolphinSwimWithPlayer { .. } => DOLPHIN_SWIM_WITH_PLAYER,
        G::DolphinJump { .. } => DOLPHIN_JUMP,
        G::DolphinMoveToItem { .. } => MOVE_TO_ITEM,
        G::DolphinPlayWithItems { .. } => PLAY_WITH_ITEMS,
        G::FollowRidden { .. } => FOLLOW_PLAYER_RIDDEN_ENTITY,
        G::MoveTowardsTarget { .. } => MOVE_TOWARDS_TARGET,
        G::TurtlePanic { .. } => TURTLE_PANIC,
        G::TurtleBreed { .. } => TURTLE_BREED,
        G::TurtleLayEgg(_) => TURTLE_LAY_EGG,
        G::TurtleGoToWater(_) => TURTLE_GO_TO_WATER,
        G::TurtleGoHome { .. } => TURTLE_GO_HOME,
        G::TurtleTravel { .. } => TURTLE_TRAVEL,
        G::TurtleStroll { .. } => TURTLE_RANDOM_STROLL,
        G::StriderGoToLava(_) => STRIDER_GO_TO_LAVA,
        G::BeePollinate { .. } => BEE_POLLINATE,
        G::BeeGrowCrop => BEE_GROW_CROP,
        G::BeeWander => BEE_WANDER,
        G::BeeGoToKnownFlower { .. } => BEE_GO_TO_KNOWN_FLOWER,
        G::BeeValidateFlower { .. } => VALIDATE_FLOWER,
        G::BeeValidateHive { .. } => VALIDATE_HIVE,
        G::BeeEnterHive => BEE_ENTER_HIVE,
        G::BeeLocateHive => BEE_LOCATE_HIVE,
        G::BeeGoToHive { .. } => BEE_GO_TO_HIVE,
        G::GolemStroll { back: true, .. } => MOVE_BACK_TO_VILLAGE,
        G::GolemStroll { .. } => GOLEM_RANDOM_STROLL_IN_VILLAGE,
        G::OfferFlower { .. } => OFFER_FLOWER,
        G::DefendVillage { .. } => DEFEND_VILLAGE_TARGET,
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFEND_VILLAGE_TARGET, SKELETON_MELEE};

    #[test]
    fn keys_of_paper_and_class_names_mean_the_class() {
        assert!(DEFEND_VILLAGE_TARGET.is("minecraft:iron_golem_defend_village"));
        assert!(DEFEND_VILLAGE_TARGET.is("minecraft:defend_village_target"));
        assert!(!DEFEND_VILLAGE_TARGET.is("minecraft:defend_village"));
        assert!(SKELETON_MELEE.is("minecraft:skeleton_melee"));
        // The key of another class on Paper.
        assert!(!SKELETON_MELEE.is("minecraft:melee_attack"));
    }
}
