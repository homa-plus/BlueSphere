//! The play handlers' part of a player's tick.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;
use crate::blocks::WorldLevel;
use soulshale_game::player::{Actor, PlayContext};

/// The ticking player of [`WorldPlayers`].
pub(super) struct Ticking {
    pub(super) id: EntityId,
    pub(super) aabb: Aabb,
    pub(super) uuid: u128,
    pub(super) actor: Actor,
}

/// The play handlers' tick and the block breaks of Paper's API.
#[inline]
pub(super) fn tick_play(
    ctx: &TickShared<'_>,
    level: &mut Level,
    player: &mut PlayerData,
    me: &Ticking,
    target: Option<BlockPos>,
) -> bool {
    let Ticking {
        id,
        aabb,
        uuid: _,
        actor,
    } = *me;
    let sink = std::sync::Arc::clone(&player.connection.sink);
    let op = actor.permission_level > 0;
    let protection = ctx.protection;
    let protected = |pos: BlockPos| protection.protects(pos, op);
    let mut level = WorldLevel {
        level: &mut *level,
        spectators: ctx.spectators,
        actor: Some((id, aabb)),
        dimension: ctx.dimension_name,
    };
    let mut drops = Vec::new();
    let mut hands = Vec::new();
    let hooks = crate::plugins::hooks(ctx.global, ctx.dimension_name);
    let parked = player.park(level.level, id);
    let mut play = PlayContext {
        level: &mut level,
        inventory: &mut player.inventory,
        connection: Some(soulshale_game::hooks::LentConnection::new(
            &player.connection,
            player.survival.flying,
        )),
        moved: Vec::new(),
        stood: None,
        survival: Some(&mut player.survival),
        recipe_book: Some(&mut player.recipe_book),
        actor,
        data: &ctx.global.world.game(),
        spawn_protected: &protected,
        drops: &mut drops,
        swings: &mut hands,
        hooks: &hooks,
        stats: Some(std::cell::RefCell::new(&mut player.stats)),
        advancements: Some(&mut player.advancements),
    };
    let mut broken = false;
    if let Some(pos) = target {
        broken = play.destroy_block(pos, None);
    } else {
        player.connection.play.tick(&mut play, sink.as_ref());
        for pos in std::mem::take(&mut player.connection.paper.breaks) {
            play.destroy_block(pos, Some(sink.as_ref()));
        }
    }
    let (stood, moved) = (play.stood.take(), std::mem::take(&mut play.moved));
    let game_mode = play.actor.game_mode;
    if parked {
        player.unpark(level.level, id);
    }
    if game_mode != player.game_mode {
        player.game_mode_changed(game_mode);
    }
    player.follow_action(level.level, id, stood, moved);
    broken
}
