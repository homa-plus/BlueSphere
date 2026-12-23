//! Server-wide calls: broadcasts, statistics, the server list text, access lists.

use soulshale_abi::server::ServerStats;

use crate::error::{ErrorCode, Result};
use crate::raw;
use crate::text::Text;

/// Sends a chat message to every player.
pub fn broadcast(message: impl Into<Text>) -> Result<()> {
    raw::server::broadcast(&message.into())
}

/// The server's tick times, players, entities and chunks.
pub fn stats() -> Result<ServerStats> {
    raw::server::stats()
}

/// The Minecraft version and the software a server runs ([`version`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerVersion {
    /// The name of the Minecraft version, e.g. `26.4.1` (Paper's `getMinecraftVersion`).
    pub game: String,
    /// The Java protocol version of `game`.
    pub protocol: i32,
    /// The name of the server software, e.g. `Soulshale`.
    pub software: String,
    /// The version of the server software, e.g. `0.1.0-beta.36`.
    pub software_version: String,
}

/// The Minecraft version and the software the server runs. From any thread; it stays the same
/// while the server runs.
pub fn version() -> Result<ServerVersion> {
    let mut found = None;
    raw::server::version(&mut |v| {
        // SAFETY: the host's strings are valid during the call.
        let text = |s| unsafe { crate::text::str(s) }.to_owned();
        found = Some(ServerVersion {
            game: text(v.game),
            protocol: v.protocol,
            software: text(v.software),
            software_version: text(v.software_version),
        });
    })?;
    found.ok_or_else(|| ErrorCode::NotFound.into())
}

/// The text of the server list as it is now: what a plugin last set with [`set_motd`], else the
/// configured one. From any thread.
pub fn motd() -> Result<Text> {
    raw::server::motd().map(Text::json)
}

/// Sets the text of the server list until the server stops; [`motd`] returns it at once.
pub fn set_motd(motd: &Text) -> Result<()> {
    raw::server::set_motd(motd)
}
