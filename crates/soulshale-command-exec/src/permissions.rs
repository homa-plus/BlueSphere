//! What a player may run, on its client: the permission level and the command tree, sent when it
//! joins or travels and again when its permissions change.

use std::sync::Arc;

use soulshale_game::entities::Entities;
use soulshale_game::player::PacketSink;
use soulshale_protocol::packets::play::clientbound::Commands;
use soulshale_server_state::player_list::PlayerEntry;
use soulshale_world::entity::EntityId;

use crate::{
    CommandFrame, CommandSource, Parts, SourceKind, WorldId, exec, permission_event, select,
};

/// The permission level of a player: its operator level or 0.
pub fn permission_level(global: &Parts<'_>, uuid: u128) -> u8 {
    global.roster.access.op_level(uuid).unwrap_or(0)
}

/// The source of a player of this world.
pub fn player_source(
    entities: &Entities,
    global: &Parts<'_>,
    frame: &dyn CommandFrame,
    id: EntityId,
    world: WorldId,
) -> Option<CommandSource> {
    let entity = entities.store.get(id)?;
    let player = entities.player(id)?;
    let uuid = entity.uuid();
    let name = player.profile.name.clone();
    let target = select::local(entities, world, id)?;
    Some(CommandSource::new(
        frame.arc(),
        SourceKind::Player {
            uuid,
            name,
            sink: Arc::clone(&player.connection.sink),
        },
        permission_level(global, uuid),
        world,
        entity.pos(),
        (entity.rot().y_rot, entity.rot().x_rot),
        Some(target.source_entity()),
    ))
}

/// The tree packet for a source (`Commands.sendCommands`).
pub fn tree_packet(global: &Parts<'_>, source: &CommandSource) -> Commands {
    Commands(global.systems.commands().to_tree(source))
}

/// Sends a joining player its permission level and command tree.
pub fn send_permissions(
    global: &Parts<'_>,
    sink: &dyn PacketSink,
    entity_id: i32,
    source: &CommandSource,
) {
    sink.send(&permission_event(entity_id, source.level));
    sink.send(&tree_packet(global, source));
}

/// `sendPlayerPermissionLevel` of a player on its way into `world`, before it is in the
/// world's entities (`ServerPlayer.teleport` sends it before the player moves); without
/// `tree` only the operator level (the command tree goes out later).
#[allow(
    clippy::too_many_arguments,
    reason = "the player's parts while it travels"
)]
pub fn send_traveller_permissions(
    global: &Parts<'_>,
    frame: &dyn CommandFrame,
    sink: &Arc<dyn PacketSink>,
    entity_id: i32,
    uuid: u128,
    name: String,
    world: WorldId,
    pos: soulshale_base::Vec3,
    rot: (f32, f32),
    tree: bool,
) {
    let source = CommandSource::new(
        frame.arc(),
        SourceKind::Player {
            uuid,
            name,
            sink: Arc::clone(sink),
        },
        permission_level(global, uuid),
        world,
        pos,
        rot,
        None,
    );
    if tree {
        send_permissions(global, sink.as_ref(), entity_id, &source);
    } else {
        sink.send(&permission_event(entity_id, source.level));
    }
}

/// `PlayerList.sendPlayerPermissionLevel` after `op`/`deop`: on the player's world.
pub fn permissions_changed(global: &Parts<'_>, frame: &dyn CommandFrame, uuid: u128) {
    let Some(entry) = global
        .roster
        .players
        .snapshot()
        .into_iter()
        .find(|p| p.uuid.0 == uuid)
    else {
        return;
    };
    listed_permissions_changed(global, frame, &entry);
}

/// [`permissions_changed`] for an entry of the player list: for many players at once, without
/// a search in the list for each.
pub fn listed_permissions_changed(
    global: &Parts<'_>,
    frame: &dyn CommandFrame,
    entry: &PlayerEntry,
) {
    let uuid = entry.uuid.0;
    sync_rate_exempt(global, uuid, entry.details.as_deref());
    let world = entry.world;
    frame.run_in_world(world, move |w| {
        let frame = w.frame().arc();
        let entities = w.entities();
        let Some(id) = exec::find_player(entities, uuid) else {
            return;
        };
        let (Some(source), Some(entity)) = (
            player_source(entities, &frame.parts(), &*frame, id, w.id()),
            entities.store.get(id),
        ) else {
            return;
        };
        if let SourceKind::Player { sink, .. } = &source.kind {
            send_permissions(
                &frame.parts(),
                sink.as_ref(),
                entity.network_id().0,
                &source,
            );
        }
    });
}

/// Tells the player's connection whether it is exempt from the chat and command volume
/// limits: like Vanilla's spam throttle (`detectRateSpam`), operators are.
pub fn sync_rate_exempt(
    global: &Parts<'_>,
    uuid: u128,
    details: Option<&soulshale_net::ClientDetails>,
) {
    if let Some(details) = details {
        details.set_rate_exempt(global.roster.access.op_level(uuid).is_some());
    }
}
