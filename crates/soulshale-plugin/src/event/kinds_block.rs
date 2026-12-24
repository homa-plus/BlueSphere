//! Generated from the ABI's definition of the events by `tests/generated.rs`: do not edit.

#![allow(clippy::doc_markdown, reason = "the documentation is the definition's")]
#![allow(clippy::wildcard_imports, reason = "every record of the events")]

use soulshale_abi as abi;

use super::EventKind;
use super::records::*;

///  An entity is about to mount a vehicle (`VehicleEvent`); cancellable.
#[derive(Debug)]
pub enum VehicleEnter {}

impl EventKind for VehicleEnter {
    const KIND: u32 = abi::events::event::VEHICLE_ENTER;
    type Event<'a> = VehicleEvent<'a>;
}

///  An entity is about to leave its vehicle (`VehicleEvent`); cancellable where
///  Vanilla lets it stay.
#[derive(Debug)]
pub enum VehicleExit {}

impl EventKind for VehicleExit {
    const KIND: u32 = abi::events::event::VEHICLE_EXIT;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 1.5. A boat or minecart is about to enter the world, from its item, a
///  dispenser, `/summon`, a structure or a plugin's spawn, before its `ENTITY_SPAWN`
///  (`VehicleEvent`: `passenger` is the player who
///  places it from its item, else zero); cancellable: it is not added and an item
///  stays.
#[derive(Debug)]
pub enum VehicleCreate {}

impl EventKind for VehicleCreate {
    const KIND: u32 = abi::events::event::VEHICLE_CREATE;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 1.5. A boat or minecart is about to take damage
///  (`VehicleDamageEvent`); cancellable.
#[derive(Debug)]
pub enum VehicleDamage {}

impl EventKind for VehicleDamage {
    const KIND: u32 = abi::events::event::VEHICLE_DAMAGE;
    type Event<'a> = VehicleDamageEvent<'a>;
}

///  Since 1.5. A boat or minecart is about to break from damage
///  (`VehicleDamageEvent`); cancellable: it
///  stays with its damage.
#[derive(Debug)]
pub enum VehicleDestroy {}

impl EventKind for VehicleDestroy {
    const KIND: u32 = abi::events::event::VEHICLE_DESTROY;
    type Event<'a> = VehicleDamageEvent<'a>;
}

///  Since 1.5. A boat or minecart moved this tick
///  (`VehicleMoveEvent`). Read-only context.
#[derive(Debug)]
pub enum VehicleMove {}

impl EventKind for VehicleMove {
    const KIND: u32 = abi::events::event::VEHICLE_MOVE;
    type Event<'a> = VehicleMoveEvent<'a>;
}

///  Since 1.5. A boat or minecart ticks (`VehicleEvent`,
///  no passenger). Read-only context.
#[derive(Debug)]
pub enum VehicleUpdate {}

impl EventKind for VehicleUpdate {
    const KIND: u32 = abi::events::event::VEHICLE_UPDATE;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 1.5. A boat or minecart ran into a block
///  (`VehicleBlockEvent`); since 1.22 also
///  the mobs Bukkit counts as vehicles (pigs, striders, horses and their kin,
///  camels, happy ghasts, nautiluses). Read-only context.
#[derive(Debug)]
pub enum VehicleBlockCollision {}

impl EventKind for VehicleBlockCollision {
    const KIND: u32 = abi::events::event::VEHICLE_BLOCK_COLLISION;
    type Event<'a> = VehicleBlockEvent<'a>;
}

///  Since 1.5. A boat or minecart is about to push or pick up an entity
///  (`VehicleCollisionEvent`); cancellable:
///  neither happens.
#[derive(Debug)]
pub enum VehicleEntityCollision {}

impl EventKind for VehicleEntityCollision {
    const KIND: u32 = abi::events::event::VEHICLE_ENTITY_COLLISION;
    type Event<'a> = VehicleCollisionEvent<'a>;
}

///  A player is about to break a block (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum BlockBreak {}

impl EventKind for BlockBreak {
    const KIND: u32 = abi::events::event::BLOCK_BREAK;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A player is about to place a block (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum BlockPlace {}

impl EventKind for BlockPlace {
    const KIND: u32 = abi::events::event::BLOCK_PLACE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A broken block is about to drop (`BlockDropEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDrop {}

impl EventKind for BlockDrop {
    const KIND: u32 = abi::events::event::BLOCK_DROP;
    type Event<'a> = BlockDropEvent<'a>;
}

///  A crop, stem, cactus, cane, sapling stage or similar grows
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockGrow {}

impl EventKind for BlockGrow {
    const KIND: u32 = abi::events::event::BLOCK_GROW;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block forms: snow, ice, concrete, obsidian, cobblestone
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockForm {}

impl EventKind for BlockForm {
    const KIND: u32 = abi::events::event::BLOCK_FORM;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block spreads: grass, mycelium, vines, fire, sculk (`BlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BlockSpread {}

impl EventKind for BlockSpread {
    const KIND: u32 = abi::events::event::BLOCK_SPREAD;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block fades: ice and snow melt, coral dies, fire goes out, farmland dries
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockFade {}

impl EventKind for BlockFade {
    const KIND: u32 = abi::events::event::BLOCK_FADE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Leaves decay (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum LeavesDecay {}

impl EventKind for LeavesDecay {
    const KIND: u32 = abi::events::event::LEAVES_DECAY;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A fluid flows into a block (`FluidFlowEvent`); cancellable.
#[derive(Debug)]
pub enum BlockFluidFlow {}

impl EventKind for BlockFluidFlow {
    const KIND: u32 = abi::events::event::BLOCK_FLUID_FLOW;
    type Event<'a> = FluidFlowEvent<'a>;
}

///  Fire destroys a block (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockBurn {}

impl EventKind for BlockBurn {
    const KIND: u32 = abi::events::event::BLOCK_BURN;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block catches fire (`IgniteEvent`); cancellable.
#[derive(Debug)]
pub enum BlockIgnite {}

impl EventKind for BlockIgnite {
    const KIND: u32 = abi::events::event::BLOCK_IGNITE;
    type Event<'a> = IgniteEvent<'a>;
}

///  Bone meal is about to be used on a block, or in the water next to it, by a player, a
///  dispenser (at the block or water in front of it) or the plugin function `bone_meal`
///  (the player is nil for both) (`PlayerBlockEvent`);
///  cancellable: nothing grows; a player keeps the bone meal, a dispenser uses it up. The blocks
///  it changes: `GROWTH_BLOCKS`.
#[derive(Debug)]
pub enum BlockFertilize {}

impl EventKind for BlockFertilize {
    const KIND: u32 = abi::events::event::BLOCK_FERTILIZE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A sapling or mushroom grows into a tree or huge mushroom
///  (`StructureGrowEvent`); cancellable. The blocks it
///  changes: `GROWTH_BLOCKS`.
#[derive(Debug)]
pub enum StructureGrow {}

impl EventKind for StructureGrow {
    const KIND: u32 = abi::events::event::STRUCTURE_GROW;
    type Event<'a> = StructureGrowEvent<'a>;
}

///  A piston extends or retracts (`PistonEvent`); cancellable:
///  it stays as it is.
#[derive(Debug)]
pub enum BlockPiston {}

impl EventKind for BlockPiston {
    const KIND: u32 = abi::events::event::BLOCK_PISTON;
    type Event<'a> = PistonEvent<'a>;
}

///  A player changes a sign's text (`SignChangeEvent`); cancellable.
#[derive(Debug)]
pub enum SignChange {}

impl EventKind for SignChange {
    const KIND: u32 = abi::events::event::SIGN_CHANGE;
    type Event<'a> = SignChangeEvent<'a>;
}

///  A dispenser or dropper is about to dispense (`DispenseEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispense {}

impl EventKind for BlockDispense {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE;
    type Event<'a> = DispenseEvent<'a>;
}

///  Since 1.3. A sculk sensor or shrieker is about to receive a game event
///  (`BlockGameEvent`); cancellable.
#[derive(Debug)]
pub enum BlockReceiveGameEvent {}

impl EventKind for BlockReceiveGameEvent {
    const KIND: u32 = abi::events::event::BLOCK_RECEIVE_GAME_EVENT;
    type Event<'a> = BlockGameEvent<'a>;
}

///  Since 1.7. A note block is about to play (`NotePlayEvent`); cancellable.
#[derive(Debug)]
pub enum NotePlay {}

impl EventKind for NotePlay {
    const KIND: u32 = abi::events::event::NOTE_PLAY;
    type Event<'a> = NotePlayEvent<'a>;
}

///  Since 1.7. A bell is about to ring (`BellRingEvent`); cancellable.
#[derive(Debug)]
pub enum BellRing {}

impl EventKind for BellRing {
    const KIND: u32 = abi::events::event::BELL_RING;
    type Event<'a> = BellRingEvent<'a>;
}

///  Since 1.7. A rung bell is about to reveal raiders (`BellResonateEvent`);
///  cancellable: none glows.
#[derive(Debug)]
pub enum BellResonate {}

impl EventKind for BellResonate {
    const KIND: u32 = abi::events::event::BELL_RESONATE;
    type Event<'a> = BellResonateEvent<'a>;
}

///  Since 1.7. TNT is about to be primed (`TntPrimeEvent`); cancellable: it
///  stays.
#[derive(Debug)]
pub enum TntPrime {}

impl EventKind for TntPrime {
    const KIND: u32 = abi::events::event::TNT_PRIME;
    type Event<'a> = TntPrimeEvent<'a>;
}

///  Since 1.7. A sponge is about to absorb water (`SpongeAbsorbEvent`);
///  cancellable: it stays dry.
#[derive(Debug)]
pub enum SpongeAbsorb {}

impl EventKind for SpongeAbsorb {
    const KIND: u32 = abi::events::event::SPONGE_ABSORB;
    type Event<'a> = SpongeAbsorbEvent<'a>;
}

///  Since 1.7. Farmland's moisture changes (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum MoistureChange {}

impl EventKind for MoistureChange {
    const KIND: u32 = abi::events::event::MOISTURE_CHANGE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 1.7. A cauldron's level or content changes (`CauldronEvent`);
///  cancellable.
#[derive(Debug)]
pub enum CauldronLevelChange {}

impl EventKind for CauldronLevelChange {
    const KIND: u32 = abi::events::event::CAULDRON_LEVEL_CHANGE;
    type Event<'a> = CauldronEvent<'a>;
}

///  Since 1.7. A flowing fluid's level changes (`BlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum FluidLevelChange {}

impl EventKind for FluidLevelChange {
    const KIND: u32 = abi::events::event::FLUID_LEVEL_CHANGE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 1.7. A block is about to react to a change next to it
///  (`PhysicsEvent`); cancellable: it keeps its state. Very frequent.
///  Since 1.62 also for a block that changed itself, before its neighbours' shapes follow, for a
///  plant that cannot stay, and for every block next to a redstone wire that changed.
#[derive(Debug)]
pub enum BlockPhysics {}

impl EventKind for BlockPhysics {
    const KIND: u32 = abi::events::event::BLOCK_PHYSICS;
    type Event<'a> = PhysicsEvent<'a>;
}

///  Since 1.7. A player starts to break a block (`BlockDamageEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BlockDamage {}

impl EventKind for BlockDamage {
    const KIND: u32 = abi::events::event::BLOCK_DAMAGE;
    type Event<'a> = BlockDamageEvent<'a>;
}

///  Since 1.7. A player stops breaking a block before it broke
///  (`BlockDamageEvent`).
#[derive(Debug)]
pub enum BlockDamageAbort {}

impl EventKind for BlockDamageAbort {
    const KIND: u32 = abi::events::event::BLOCK_DAMAGE_ABORT;
    type Event<'a> = BlockDamageEvent<'a>;
}

///  Since 1.7. Whether a block may be placed where a player places it
///  (`CanBuildEvent`).
#[derive(Debug)]
pub enum BlockCanBuild {}

impl EventKind for BlockCanBuild {
    const KIND: u32 = abi::events::event::BLOCK_CAN_BUILD;
    type Event<'a> = CanBuildEvent<'a>;
}

///  Since 1.7. A dispenser is about to put armor on an entity
///  (`DispenseEntityEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispenseArmor {}

impl EventKind for BlockDispenseArmor {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE_ARMOR;
    type Event<'a> = DispenseEntityEvent<'a>;
}

///  Since 1.7. A dispenser is about to shear an entity
///  (`DispenseEntityEvent`); cancellable.
#[derive(Debug)]
pub enum BlockShearEntity {}

impl EventKind for BlockShearEntity {
    const KIND: u32 = abi::events::event::BLOCK_SHEAR_ENTITY;
    type Event<'a> = DispenseEntityEvent<'a>;
}

///  Since 1.7. A trial spawner or vault is about to eject loot
///  (`LootEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispenseLoot {}

impl EventKind for BlockDispenseLoot {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE_LOOT;
    type Event<'a> = LootEvent<'a>;
}

///  Since 1.7. A redstone component's power changes (`RedstoneEvent`): wire,
///  torches, lamps, buttons, levers, pressure plates, tripwire hooks, detector rails.
#[derive(Debug)]
pub enum BlockRedstone {}

impl EventKind for BlockRedstone {
    const KIND: u32 = abi::events::event::BLOCK_REDSTONE;
    type Event<'a> = RedstoneEvent<'a>;
}

///  Since 1.7. An entity forms a block: snow golems' snow, frost walker's ice, the rose
///  of a wither's victim (cancelled, the rose drops as an item)
///  (`EntityBlockFormEvent`); cancellable.
#[derive(Debug)]
pub enum EntityBlockForm {}

impl EventKind for EntityBlockForm {
    const KIND: u32 = abi::events::event::ENTITY_BLOCK_FORM;
    type Event<'a> = EntityBlockFormEvent<'a>;
}

///  Since 1.7. A sculk catalyst is about to bloom (`SculkBloomEvent`);
///  cancellable.
#[derive(Debug)]
pub enum SculkBloom {}

impl EventKind for SculkBloom {
    const KIND: u32 = abi::events::event::SCULK_BLOOM;
    type Event<'a> = SculkBloomEvent<'a>;
}

///  Since 1.7. A vault is about to show an item (`BlockItemEvent`);
///  cancellable.
#[derive(Debug)]
pub enum VaultDisplayItem {}

impl EventKind for VaultDisplayItem {
    const KIND: u32 = abi::events::event::VAULT_DISPLAY_ITEM;
    type Event<'a> = BlockItemEvent<'a>;
}

///  Since 1.7. A vault's state is about to change (`PlayerBlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum VaultChangeState {}

impl EventKind for VaultChangeState {
    const KIND: u32 = abi::events::event::VAULT_CHANGE_STATE;
    type Event<'a> = PlayerBlockChangeEvent<'a>;
}

///  Since 1.7. A beacon became active (`PlayerBlockEvent`, no player).
#[derive(Debug)]
pub enum BeaconActivate {}

impl EventKind for BeaconActivate {
    const KIND: u32 = abi::events::event::BEACON_ACTIVATE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 1.7. A beacon became inactive (`PlayerBlockEvent`, no player).
#[derive(Debug)]
pub enum BeaconDeactivate {}

impl EventKind for BeaconDeactivate {
    const KIND: u32 = abi::events::event::BEACON_DEACTIVATE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 1.7. A beacon is about to give a player its effect
///  (`BeaconApplyEvent`); cancellable.
#[derive(Debug)]
pub enum BeaconApplyEffect {}

impl EventKind for BeaconApplyEffect {
    const KIND: u32 = abi::events::event::BEACON_APPLY_EFFECT;
    type Event<'a> = BeaconApplyEvent<'a>;
}

///  Since 1.7. A block is broken by another block: a fluid or a piston
///  (`BlockBreakBlockEvent`).
#[derive(Debug)]
pub enum BlockBreakBlock {}

impl EventKind for BlockBreakBlock {
    const KIND: u32 = abi::events::event::BLOCK_BREAK_BLOCK;
    type Event<'a> = BlockBreakBlockEvent<'a>;
}

///  Since 1.7. The breaking progress of a block changes
///  (`BreakProgressEvent`).
#[derive(Debug)]
pub enum BlockBreakProgress {}

impl EventKind for BlockBreakProgress {
    const KIND: u32 = abi::events::event::BLOCK_BREAK_PROGRESS;
    type Event<'a> = BreakProgressEvent<'a>;
}

///  Since 1.7. A dispenser or dropper found nothing to dispense
///  (`PlayerBlockEvent`, no player). Since 1.67
///  cancellable: its click does not play.
#[derive(Debug)]
pub enum BlockFailedDispense {}

impl EventKind for BlockFailedDispense {
    const KIND: u32 = abi::events::event::BLOCK_FAILED_DISPENSE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 1.7. A dispenser or dropper chose the slot it dispenses from
///  (`PreDispenseEvent`); cancellable.
#[derive(Debug)]
pub enum BlockPreDispense {}

impl EventKind for BlockPreDispense {
    const KIND: u32 = abi::events::event::BLOCK_PRE_DISPENSE;
    type Event<'a> = PreDispenseEvent<'a>;
}

///  Since 1.7. A dragon egg is about to appear after a dragon fight
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum DragonEggForm {}

impl EventKind for DragonEggForm {
    const KIND: u32 = abi::events::event::DRAGON_EGG_FORM;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 1.7. A player is about to shear a block: a pumpkin, a beehive
///  (`ShearBlockEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerShearBlock {}

impl EventKind for PlayerShearBlock {
    const KIND: u32 = abi::events::event::PLAYER_SHEAR_BLOCK;
    type Event<'a> = ShearBlockEvent<'a>;
}

///  Since 1.7. A projectile hit a target block (`TargetHitEvent`);
///  cancellable: no signal.
#[derive(Debug)]
pub enum TargetHit {}

impl EventKind for TargetHit {
    const KIND: u32 = abi::events::event::TARGET_HIT;
    type Event<'a> = TargetHitEvent<'a>;
}

///  Since 1.7. A block is about to be destroyed by the world: it lost its support or
///  was removed with drops (`BlockDestroyEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDestroy {}

impl EventKind for BlockDestroy {
    const KIND: u32 = abi::events::event::BLOCK_DESTROY;
    type Event<'a> = BlockDestroyEvent<'a>;
}

///  Since 1.7. An item is about to be composted by a hopper, since 1.52 also by a
///  villager or player (`CompostEvent`); cancellable:
///  an entity keeps the item.
#[derive(Debug)]
pub enum CompostItem {}

impl EventKind for CompostItem {
    const KIND: u32 = abi::events::event::COMPOST_ITEM;
    type Event<'a> = CompostEvent<'a>;
}

///  Since 1.29. The record kind of a `PhysicsBatchEvent`: the
///  `BLOCK_PHYSICS` events of one block change's neighbours in one call, for handlers
///  subscribed to `BLOCK_PHYSICS` with `subscribe_flag::BATCH`. Not subscribable
///  itself (`crate::status::UNSUPPORTED`) and not among the fired kinds.
#[derive(Debug)]
pub enum BlockPhysicsBatch {}

impl EventKind for BlockPhysicsBatch {
    const KIND: u32 = abi::events::event::BLOCK_PHYSICS_BATCH;
    type Event<'a> = PhysicsBatchEvent<'a>;
}

///  Since 1.70. A sapling, mushroom or fungus that grows, or bone meal, is about to
///  change blocks: all of them, before the first one changes
///  (`GrowthBlocksEvent`). A handler can take
///  single blocks out or change their states. Cancellable: nothing grows; a player
///  keeps the bone meal, a dispenser uses it up, `bone_meal` answers false. After
///  `BLOCK_FERTILIZE`, `STRUCTURE_GROW` and, for a stem's fruit, `BLOCK_GROW`; not
///  when no block changes (a tree without room, a flower that only drops) and not
///  for farmer villagers.
#[derive(Debug)]
pub enum GrowthBlocks {}

impl EventKind for GrowthBlocks {
    const KIND: u32 = abi::events::event::GROWTH_BLOCKS;
    type Event<'a> = GrowthBlocksEvent<'a>;
}
