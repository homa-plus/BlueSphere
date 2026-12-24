//! What stands for the acting player's connection while the player is back in its level.

use crate::state::hooks::SeenConnection;

/// The acting player's connection fields while the connection handles its own packets: those
/// the handlers read, and what a connection that stands for it needs ([`Stand`]).
#[derive(Clone, Copy, Debug)]
pub struct LentConnection {
    /// The fields the handlers read.
    pub seen: SeenConnection,
    /// Where [`SeenConnection::teleport`] leads.
    pub teleport_to: Option<soulshale_base::Vec3>,
    /// Whether the player is changing its dimension.
    pub changing_dimension: bool,
    /// Whether the player rides a vehicle.
    pub passenger: bool,
    /// `getKnownMovement`: the client's last move of this client tick.
    pub known_movement: soulshale_base::Vec3,
    /// The entity a spectator watches through.
    pub camera: Option<soulshale_world::entity::EntityId>,
    /// The last action of the player.
    pub last_action: soulshale_platform::time::Instant,
    /// The connection's sprint changes so far.
    pub sprint_changes: u32,
    /// A connection in memory; a virtual one.
    pub kind: (bool, bool),
    /// `PaperPlayer`'s `transferred`, `jumping`, `no_jump_delay` and `flying_fall_damage`.
    pub paper: (bool, bool, u8, Option<bool>),
    /// Where the handled packets put the player: its entity follows after them. `None` where
    /// the entity stands there already.
    pub body: Option<super::movement::Body>,
}

impl std::ops::Deref for LentConnection {
    type Target = SeenConnection;

    fn deref(&self) -> &SeenConnection {
        &self.seen
    }
}

impl std::ops::DerefMut for LentConnection {
    fn deref_mut(&mut self) -> &mut SeenConnection {
        &mut self.seen
    }
}

/// What a player has besides its action's pieces: who it is, and a connection of its own to its
/// client ([`crate::state::hooks::LentPlay::stand_in`]).
#[derive(Debug)]
pub struct Stand {
    /// Its profile.
    pub profile: crate::state::profile::GameProfile,
    /// A connection to its client, new but for the client's end; what it is like now comes from
    /// the lent one.
    pub connection: super::connection::Connection,
}
