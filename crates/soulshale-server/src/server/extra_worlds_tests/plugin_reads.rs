//! What placeholder plugins read from any thread: the server's current message of the day and a
//! player's display and player list names; and the texts of plugins on the console.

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

/// A plugin with English texts of its own.
struct Texts;

impl soulshale_plugin::Plugin for Texts {
    fn load(_: &mut soulshale_plugin::Load<Self>) -> soulshale_plugin::Result<Self> {
        soulshale_plugin::translations::register(
            "en_us",
            r#"{"texts.saved": "Saved %s to %s", "texts.name": "the arena"}"#,
        )?;
        Ok(Self)
    }
}

extern "C" fn texts() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Texts>>()
}

/// The console, the log and RCON show a plugin's own translatable text in English, also inside
/// another text, while the plugin runs; a text without a pattern keeps its fallback.
#[test]
fn the_console_shows_the_texts_of_plugins() {
    use soulshale_protocol::text::Component;
    if !own_process::is_own(module_path!(), "the_console_shows_the_texts_of_plugins") {
        return;
    }
    let (_dir, server) = start("plugin-console-texts", "");
    let host = &server.global.plugin.plugins;
    let manifest = "id = \"texts\"\nname = \"texts\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"texts\"\n";
    host.load_linked(manifest, texts).expect("the plugin loads");
    let name = Component::translatable("texts.name", vec![]);
    let saved = Component::translatable("texts.saved", vec![Component::text("3"), name]);
    let mut nested = Component::text("[Arena] ");
    nested.extra.push(saved);
    let edge = &server.global.edge;
    assert_eq!(edge.english(&nested), "[Arena] Saved 3 to the arena");
    assert_eq!(edge.console_text(&nested), "[Arena] Saved 3 to the arena");
    let unknown = Component::translatable("texts.unknown", vec![]);
    assert_eq!(edge.english(&unknown), "texts.unknown");
    host.turn_off(
        "texts",
        &mut soulshale_plugin_host::NoWorlds,
        Box::new(|_| ()),
    )
    .expect("the plugin stops");
    assert_eq!(edge.english(&nested), "[Arena] texts.saved");
}
