//! The acting player standing in its level for a plugin's command.
//!
//! While a player's packets are handled its [`PlayerData`] is out of the level, its pieces are
//! with the handler of the packet. A command reads and changes whole players of a whole level.
//! So for a command inside the player's own event the handler gives its pieces back
//! ([`crate::hooks::LentPlay::stand_in`]): they move into a [`PlayerData`] of the level, the
//! command runs, and they move out again. Nothing of the player exists twice. Its connection
//! alone cannot move, a packet of it is being handled: another connection to the same client
//! stands for it ([`Stand`]) and the real one takes over what happened to that
//! ([`Connection::adopt`]). An action that cannot let go of a piece refuses, before anything is
//! changed; the command then waits for the world's next apply point.

use std::sync::{Mutex, PoisonError};

use soulshale_world::entity::{EntityId, Rotation};

use super::acting::{apply_moves, body_of};
use super::{Body, ClientInformation, Connection, Movement, PlayerData};
use crate::hooks::{LentConnection, Stand, Stands};
use crate::item::ItemStack;
use crate::level::Level;
use crate::state::acting::{Acting, Rest, Stood};

/// Runs `f` on the whole `level`, every acting player standing in it. `false`, with nothing
/// done, when one of them is out of the level and not all of it is there.
pub(crate) fn stand_in(
    level: &mut Level,
    stands: &mut Stands<'_>,
    f: &mut dyn FnMut(&mut Level),
) -> bool {
    let mut chain = unlinked(level.entities.acting.take());
    let ready = stands_of(level, &chain, stands);
    let Some(ready) = ready else {
        level.entities.acting = linked(chain);
        return false;
    };
    let before = level.entities.standing.len();
    let mut starts = Vec::with_capacity(ready.len());
    for (acting, (stand, rest)) in chain.iter_mut().zip(ready) {
        starts.push(enter(level, acting, stand, rest));
        level.entities.standing.push(acting.entity);
    }
    // A panic of the command must not take the players with it: it fails, as an exception in a
    // Vanilla command does.
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(level)));
    if ran.is_err() {
        log::error!("A command inside a player's event failed");
    }
    level.entities.standing.truncate(before);
    for (acting, start) in chain.iter_mut().zip(starts).rev() {
        leave(level, acting, &start);
    }
    level.entities.acting = linked(chain);
    // Whatever the actions under way hold a copy of, they read again.
    level.note_plugin_write();
    true
}

/// What every player of `chain` needs to stand in `level`; `None` when one cannot, or when a
/// player that is not in the chain is out of the level.
fn stands_of(
    level: &mut Level,
    chain: &[Acting],
    stands: &mut Stands<'_>,
) -> Option<Vec<(Stand, Rest)>> {
    let entities = &mut *level.entities;
    let whole = |a: &Acting| {
        a.inventory.is_some()
            && !a.menu_out
            && a.stats.is_some()
            && a.recipe_book.is_some()
            && a.advancements.is_some()
            && entities.rests.iter().any(|(id, _)| *id == a.entity)
    };
    // The rows go to the end, each to the one it has: the first one taken out is the last.
    let rows = (entities.kinds.players.len()..).zip(chain);
    let placed = rows
        .into_iter()
        .all(|(row, a)| entities.player_row(a.entity) == u32::try_from(row).ok() && whole(a));
    let here = |id: EntityId| {
        entities.player_row(id).is_none()
            || entities.player(id).is_some()
            || chain.iter().any(|a| a.entity == id)
    };
    if !placed || !entities.players_by_uuid.values().all(|&id| here(id)) {
        return None;
    }
    let found = chain.iter().map(|a| stands(a.uuid));
    let found = found.collect::<Option<Vec<Stand>>>()?;
    let rests = chain.iter().filter_map(|a| {
        let at = entities.rests.iter().rposition(|(id, _)| *id == a.entity)?;
        Some(entities.rests.swap_remove(at).1)
    });
    Some(found.into_iter().zip(rests).collect())
}

/// Where a player stood before the command and what its connection had then.
struct Start {
    body: Option<Body>,
    teleport: i32,
    moved: bool,
}

/// Moves the pieces of `acting` into a player of `level`, at the end of the rows.
fn enter(level: &mut Level, acting: &mut Acting, stand: Stand, rest: Rest) -> Start {
    let id = acting.entity;
    let lent = acting.connection;
    let entities = &mut *level.entities;
    // The packets moved the player already, its entity follows after them.
    if let (Some(body), Some(mut entity)) = (lent.body, entities.store.get_mut(id)) {
        if entity.as_ref().pos() != body.pos {
            entity.set_pos(body.pos);
        }
        let y_head_rot = entity.as_ref().rot().y_head_rot;
        entity.set_rot(Rotation {
            y_rot: body.y_rot,
            x_rot: body.x_rot,
            y_head_rot,
        });
    }
    let body = entities.store.get(id).map(|e| body_of(&e));
    let stood = acting.stood.take().map(|stood| *stood);
    let moved = stood.as_ref().is_some_and(|s| s.body.is_some()) || !acting.moved.is_empty();
    let mut connection = stood.map_or(stand.connection, |stood| stood.connection);
    let earlier = std::mem::take(&mut acting.moved);
    connection.stand_for(&lent, body.map(|b| b.pos), earlier.len());
    connection.chunks.view = Some(rest.chunk_view);
    if let Some(mut body) = body {
        let sink = std::sync::Arc::clone(&connection.sink);
        apply_moves(earlier, &mut connection.movement, &mut body, sink.as_ref());
    }
    let start = Start {
        body,
        teleport: connection.movement.last_teleport(),
        moved,
    };
    let mut survival = std::mem::take(&mut acting.survival);
    survival.flying = lent.flying;
    let stats = acting.stats.take().unwrap_or_default();
    let Some(advancements) = acting.advancements.take() else {
        // `stands_of` asked for it.
        return start;
    };
    let player = PlayerData {
        profile: stand.profile,
        game_mode: acting.game_mode,
        previous_game_mode: rest.previous_game_mode,
        client: rest.client,
        chunk_view: rest.chunk_view,
        connection,
        inventory: acting.inventory.take().unwrap_or_default(),
        last_equipment: rest.last_equipment,
        survival,
        post_effects: rest.post_effects,
        stats: stats.into_inner().unwrap_or_else(PoisonError::into_inner),
        advancements,
        recipe_book: acting.recipe_book.take().unwrap_or_default(),
    };
    entities.kinds.players.push(id, player);
    start
}

/// Moves the player back into the pieces of `acting`.
fn leave(level: &mut Level, acting: &mut Acting, start: &Start) {
    let id = acting.entity;
    let entities = &mut *level.entities;
    let taken = entities
        .player_row(id)
        .and_then(|row| Some((row, entities.kinds.players.swap_remove(row)?)));
    let Some((row, (player, other))) = taken else {
        log::error!("A command took the acting player out of its world");
        return;
    };
    if let Some(other) = other {
        entities.store.set_kind_row(other, row);
        let last = u32::try_from(entities.kinds.players.len()).unwrap_or(u32::MAX);
        entities.store.set_kind_row(id, last);
    }
    let body = entities.store.get(id).map(|e| body_of(&e));
    let connection = player.connection;
    let at = |b: Option<Body>| b.map(|b| (b.pos, b.y_rot.to_bits(), b.x_rot.to_bits()));
    let moved = start.moved
        || at(start.body) != at(body)
        || connection.movement.last_teleport() != start.teleport;
    let stays = acting.connection.body.is_some();
    acting.connection = LentConnection::new(&connection, player.survival.flying);
    acting.connection.body = body.filter(|_| stays);
    if let Some(body) = body {
        acting.on_ground = acting.on_ground.map(|_| body.on_ground);
    }
    acting.stood = Some(Box::new(Stood {
        connection,
        body: body.filter(|_| moved),
    }));
    acting.selected = player.inventory.selected;
    acting.game_mode = player.game_mode;
    acting.survival = player.survival;
    acting.stats = Some(Mutex::new(player.stats));
    acting.recipe_book = Some(player.recipe_book);
    acting.advancements = Some(player.advancements);
    acting.inventory = Some(player.inventory);
    let rest = Rest {
        client: player.client,
        chunk_view: player.chunk_view,
        last_equipment: player.last_equipment,
        post_effects: player.post_effects,
        previous_game_mode: player.previous_game_mode,
    };
    entities.rests.push((id, rest));
}

/// The acting players from the inside, each on its own.
fn unlinked(acting: Option<Box<Acting>>) -> Vec<Acting> {
    let mut chain = Vec::new();
    let mut next = acting;
    while let Some(mut acting) = next {
        next = acting.outer.take();
        chain.push(*acting);
    }
    chain
}

/// The chain of [`unlinked`] again.
fn linked(chain: Vec<Acting>) -> Option<Box<Acting>> {
    chain.into_iter().rev().fold(None, |outer, mut acting| {
        acting.outer = outer;
        Some(Box::new(acting))
    })
}

impl Level {
    /// Runs `f` on this level with every acting player standing in it, where the caller has let
    /// go of all of it; `false`, with nothing done, when a player is out of it
    /// ([`crate::hooks::LentPlay::stand_in`]).
    pub fn stand_in(&mut self, stands: &mut Stands<'_>, f: &mut dyn FnMut(&mut Level)) -> bool {
        stand_in(self, stands, f)
    }
}

impl PlayerData {
    /// Moves what the handlers of this player's packets do not need into `level` until
    /// [`Self::unpark`], for the commands its events run. Only with plugins; whether it did.
    pub fn park(&mut self, level: &mut Level, id: EntityId) -> bool {
        let rests = &mut level.entities.rests;
        if level.hooks.is_none() || rests.iter().any(|(other, _)| *other == id) {
            return false;
        }
        let client = std::mem::replace(&mut self.client, ClientInformation::none());
        let equipment = &mut self.last_equipment;
        rests.push((
            id,
            Rest {
                client,
                chunk_view: self.chunk_view,
                last_equipment: std::mem::replace(equipment, [const { ItemStack::EMPTY }; 6]),
                post_effects: std::mem::take(&mut self.post_effects),
                previous_game_mode: self.previous_game_mode,
            },
        ));
        true
    }

    /// Moves it back after [`Self::park`] answered `true`.
    pub fn unpark(&mut self, level: &mut Level, id: EntityId) {
        let rests = &mut level.entities.rests;
        let Some(at) = rests.iter().rposition(|(other, _)| *other == id) else {
            return;
        };
        let rest = rests.swap_remove(at).1;
        self.client = rest.client;
        self.last_equipment = rest.last_equipment;
        self.post_effects = rest.post_effects;
        self.previous_game_mode = rest.previous_game_mode;
    }
}

impl LentConnection {
    /// The values the packet's own handler changed since it lent them.
    pub(crate) fn follow(&mut self, movement: &Movement, body: &Body) {
        let pending = movement.pending_teleport();
        self.teleport = pending.map(|(id, _)| id);
        self.teleport_to = pending.map(|(_, pos)| pos);
        self.next_teleport = movement.last_teleport();
        self.known_movement = movement.known_movement;
        self.body = Some(*body);
    }
}

impl Connection {
    /// Makes this new connection like the one `lent` tells of, before the last `unsent` of its
    /// teleports (the client does not know them yet).
    fn stand_for(
        &mut self,
        lent: &LentConnection,
        pos: Option<soulshale_base::Vec3>,
        unsent: usize,
    ) {
        let movement = &mut self.movement;
        if let Some(pos) = pos {
            movement.reset_position(pos);
        }
        movement.awaiting_teleport = (0..unsent).fold(lent.next_teleport, |id, _| {
            super::movement::last_teleport(id)
        });
        movement.awaiting_position = lent.teleport.and(lent.teleport_to);
        if lent.loaded {
            movement.mark_client_loaded();
            movement.loaded_event = None;
        }
        movement.changing_dimension = lent.changing_dimension;
        movement.passenger = lent.passenger;
        movement.known_movement = lent.known_movement;
        self.camera = lent.camera;
        self.last_action = lent.last_action;
        self.sprint_changes = lent.sprint_changes;
        self.vehicle.input = lent.input;
        (self.chunks.memory_connection, self.is_virtual) = lent.kind;
        let paper = &mut self.paper;
        paper.view_distance = lent.view_distance;
        paper.simulation_distance = lent.simulation_distance;
        (
            paper.transferred,
            paper.jumping,
            paper.no_jump_delay,
            paper.flying_fall_damage,
        ) = lent.paper;
    }

    /// Takes over what a command did to `other`, which stood for this connection.
    pub(crate) fn adopt(&mut self, other: Connection) {
        self.movement.adopt(&other.movement);
        self.camera = other.camera;
        self.last_action = self.last_action.max(other.last_action);
        self.leave_bed |= other.leave_bed;
        if other.play.sign_editor.is_some() {
            self.play.sign_editor = other.play.sign_editor;
        }
        let breaks = std::mem::take(&mut self.paper.breaks);
        self.paper = other.paper;
        self.paper.breaks.splice(0..0, breaks);
        for chunk in other.chunks.refreshing {
            self.chunks.resend(chunk);
        }
        self.entity_actions.extend(other.entity_actions);
    }
}

impl Movement {
    /// Takes over what a command did to `other`, which stood for this movement.
    pub(crate) fn adopt(&mut self, other: &Movement) {
        if other.awaiting_teleport != self.awaiting_teleport {
            self.path.clear();
            self.awaiting_teleport = other.awaiting_teleport;
            self.awaiting_position = other.awaiting_position;
            self.awaiting_teleport_time = self.tick_count;
            self.dropped_position_ticks = 0;
            self.reset_position(other.last_good);
            self.floating.reset_ticks();
        }
        self.waiting_for_respawn |= other.waiting_for_respawn;
        self.passenger = other.passenger;
        self.chunk_move |= other.chunk_move;
    }
}
