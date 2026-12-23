//! What placeholder plugins read from any thread: the server's version, its current message of
//! the day and a player's display and player list names.

use super::*;
use serde_json::{Value, json};
use soulshale_plugin_host::Text;
use soulshale_plugin_host::api::ServerGlobal;

fn parsed(text: soulshale_plugin_host::api::Result<String>) -> Value {
    serde_json::from_str(&text.unwrap()).unwrap()
}

/// `text` as the server writes a plain text.
fn plain(text: &str) -> Value {
    soulshale_protocol::text::Component::text(text).to_json()
}

#[test]
fn plugins_read_the_version() {
    let (_dir, server) = start("plugin-version", "");
    let mut versions = Vec::new();
    ServerGlobal::version(&server.services(), &Caller::server(), &mut |v| {
        versions.push((v.protocol, v.game.len, v.software_version.len));
    })
    .unwrap();
    assert_eq!(
        versions,
        [(
            soulshale_data::version::PROTOCOL_VERSION,
            soulshale_data::version::VERSION_ID.len(),
            env!("CARGO_PKG_VERSION").len()
        )]
    );
}

/// The configured message until a plugin sets one, then that one at once and after the server
/// list took it over.
#[test]
fn plugins_read_the_current_motd() {
    let (_dir, mut server) = start("plugin-motd", "");
    let services = server.services();
    let caller = Caller::server();
    let motd = || parsed(ServerGlobal::motd(&services, &caller));
    assert_eq!(motd(), plain("A Minecraft Server"));
    let gold = r#"{"text":"Event","color":"gold"}"#;
    ServerGlobal::set_motd(&services, &caller, Text::Json(gold)).unwrap();
    assert_eq!(motd(), json!({"text": "Event", "color": "gold"}));
    server.step_once();
    assert_eq!(motd(), json!({"text": "Event", "color": "gold"}));
}

/// Display and player list name are two values: each its own, the plain name when unset.
#[test]
fn plugins_read_display_and_list_names() {
    let (_dir, mut server) = start("plugin-names", "");
    let _inbound = server.join_unread("Shown", 1, None, 2);
    server.step_until_held(WorldId(0), 1);
    let services = server.services();
    let caller = Caller::server();
    let id = Uuid::from_u128(1);
    let names = || {
        (
            parsed(PlayersGlobal::display_name(&services, &caller, id)),
            parsed(PlayersGlobal::list_name(&services, &caller, id)),
        )
    };
    let red = json!({"text": "Red", "color": "red"});
    assert_eq!(names(), (plain("Shown"), plain("Shown")));
    PlayersGlobal::set_display_name(&services, &caller, id, Text::Json(&red.to_string())).unwrap();
    assert_eq!(names(), (red.clone(), plain("Shown")));
    PlayersGlobal::set_list_name(&services, &caller, id, Text::Plain("Listed")).unwrap();
    assert_eq!(names(), (red, plain("Listed")));
    PlayersGlobal::set_display_name(&services, &caller, id, Text::Plain("")).unwrap();
    PlayersGlobal::set_list_name(&services, &caller, id, Text::Plain("")).unwrap();
    assert_eq!(names(), (plain("Shown"), plain("Shown")));
    let gone = PlayersGlobal::display_name(&services, &caller, Uuid::from_u128(2));
    assert_eq!(gone.unwrap_err().code, soulshale_abi::status::NOT_FOUND);
}
