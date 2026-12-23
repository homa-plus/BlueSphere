//! What sandboxed plugins may call.

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_abi::hosting::{ChildPlugin, ChildRights, child_state};
use soulshale_abi::interop::{ApiInfo, function_access, plugin_kind};
use soulshale_abi::status;
use soulshale_platform::fs;

use super::*;
use crate::api::hosting::HostingHost as _;

/// A running host with the plugin `layer`, whose children run in a sandbox.
pub(super) struct Sandbox {
    pub(super) host: PluginHost,
    pub(super) layer: Arc<Plugin>,
    dir: PathBuf,
}

impl Sandbox {
    pub(super) fn new(name: &str) -> Sandbox {
        let dir = soulshale_platform::env::temp_dir().join(format!(
            "soulshale-interop-{name}-{}",
            soulshale_platform::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());
        let host = running();
        let mut layer = plugin_named(&host, "layer", None);
        let mut plugins = host.inner.plugins.write().expect("the plugins");
        plugins.clear();
        let own = Arc::get_mut(&mut layer).expect("the only one");
        own.data_dir.clone_from(&dir);
        plugins.push(Arc::clone(&layer));
        drop(plugins);
        Sandbox { host, layer, dir }
    }

    /// Adds an enabled child.
    pub(super) fn child(&self, id: &'static str) -> Arc<Plugin> {
        let spec = ChildPlugin {
            size: size_of::<ChildPlugin>(),
            id: Str::new(id),
            name: Str::new(id),
            version: Str::new("1"),
            description: Str::EMPTY,
            authors: Str::EMPTY,
            website: Str::EMPTY,
            group: Str::new("WASM"),
            flags: 0,
            sha256: Str::EMPTY,
        };
        let layer = on(&self.host, &self.layer);
        let child = layer.add_child(&spec).expect("the child is added");
        let enabled = layer.set_child_state(child, child_state::ENABLED);
        assert!(enabled.is_ok());
        self.host.inner.plugin(child & 0xffff).expect("the child")
    }

    fn rights(&self, child: &Plugin, rights: &[&str]) {
        let rights: Vec<Str> = rights.iter().map(|r| Str::new(r)).collect();
        let rights = ChildRights {
            size: size_of::<ChildRights>(),
            rights: Items::new(&rights),
            grant: Str::new("/wasm grant"),
        };
        let set = on(&self.host, &self.layer).set_child_rights(child.abi_id, &rights);
        assert!(set.is_ok());
    }

    /// Calls `function` of `api`; its answer or the refusal's text.
    fn ask(&self, caller: &Arc<Plugin>, api: &str, function: &str) -> Result<Vec<u8>, String> {
        let number = find(&self.host, api, function).expect("it is there");
        call_as(&self.host, (caller, 0), NO_CTX, number, b"").map_err(|(code, text)| {
            assert_eq!(code, status::DENIED);
            text
        })
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_restricted_function_names_the_command_that_allows_it() {
    let sandbox = Sandbox::new("restricted");
    let host = &sandbox.host;
    let (native, gui) = (plugin_named(host, "shop", None), sandbox.child("my-gui"));
    sandbox.rights(&gui, &[]);
    let functions = [
        open("price"),
        function("buy", function_access::RESTRICTED, 0),
        function("unsaid", function_access::UNSAID, 0),
        function("unknown", 77, 0),
    ];
    offer(host, &native, &functions, |_, call| {
        assert_eq!(call.kind, plugin_kind::SANDBOXED);
        ok(b"yes")
    });
    assert_eq!(sandbox.ask(&gui, "shop", "price"), Ok(b"yes".to_vec()));
    for name in ["buy", "unsaid", "unknown"] {
        let text = sandbox.ask(&gui, "shop", name).expect_err("no right");
        assert!(
            text.ends_with("To allow it: /wasm grant my-gui plugins.call.shop"),
            "{text}"
        );
    }
    let mut listed = Vec::new();
    // SAFETY: the functions are valid for the callback.
    let mut list =
        |api: &ApiInfo| listed.extend(unsafe { api.functions.as_slice() }.iter().map(|f| f.access));
    assert!(on(host, &gui).apis(&mut list).is_ok());
    let restricted = function_access::RESTRICTED;
    assert_eq!(
        listed,
        [function_access::OPEN, restricted, restricted, restricted]
    );

    sandbox.rights(&gui, &["plugins.call.shop"]);
    assert_eq!(sandbox.ask(&gui, "shop", "buy"), Ok(b"yes".to_vec()));
    // Taken back at once.
    sandbox.rights(&gui, &["plugins.call.shops"]);
    assert!(sandbox.ask(&gui, "shop", "buy").is_err());
}

#[test]
fn plugins_without_a_sandbox_call_what_they_like() {
    let sandbox = Sandbox::new("free");
    let host = &sandbox.host;
    let shop = sandbox.child("shop");
    sandbox.rights(&shop, &["world.write"]);
    let functions = [function("buy", function_access::RESTRICTED, 0)];
    offer(host, &shop, &functions, |_, _| ok(b"yes"));
    let native = plugin_named(host, "claims", None);
    assert_eq!(sandbox.ask(&native, "shop", "buy"), Ok(b"yes".to_vec()));
}

/// A sandboxed plugin cannot borrow the rights of another one, also not over several stations:
/// neither those to do something nor those to call a third plugin.
#[test]
fn rights_do_not_travel_over_other_sandboxed_plugins() {
    let sandbox = Sandbox::new("stations");
    let host = &sandbox.host;
    let bank = plugin_named(host, "bank", None);
    let functions = [function("run", function_access::RESTRICTED, 0)];
    offer(host, &bank, &functions, |_, call| {
        ok(call.caller.as_bytes())
    });
    let station = |id: &'static str, next: &'static str| {
        let plugin = sandbox.child(id);
        let own = weak(host, &plugin);
        offer(host, &plugin, &[open("run")], move |ctx, _| {
            let (host, plugin) = own();
            let next = find(&host, next, "run").expect("it is there");
            match call_as(&host, (&plugin, 0), ctx, next, b"") {
                Ok(answer) => (status::OK, answer),
                Err((code, text)) => (code, text.into_bytes()),
            }
        });
        plugin
    };
    let (near, far, gui) = (
        station("near", "bank"),
        station("far", "near"),
        sandbox.child("gui"),
    );
    let holds = "plugins.call.bank";
    sandbox.rights(&near, &[holds]);
    sandbox.rights(&far, &[]);
    sandbox.rights(&gui, &[]);

    // `near` has a right `gui` lacks.
    let text = sandbox.ask(&gui, "near", "run").expect_err("no right");
    assert!(text.contains(&format!("does not have ({holds})")), "{text}");
    assert!(
        text.ends_with("/wasm grant gui plugins.call.near"),
        "{text}"
    );
    // `far` has none, so it may be called; its own call is refused for `far`.
    let text = sandbox.ask(&gui, "far", "run").expect_err("no right");
    assert!(
        text.ends_with("/wasm grant far plugins.call.near"),
        "{text}"
    );
    // Once `far` may call `near`, `gui` may no longer call `far`.
    sandbox.rights(&far, &["plugins.call.near"]);
    let text = sandbox.ask(&gui, "far", "run").expect_err("no right");
    assert!(text.ends_with("/wasm grant gui plugins.call.far"), "{text}");
    sandbox.rights(&gui, &["plugins.call.far"]);
    assert_eq!(sandbox.ask(&gui, "far", "run"), Ok(b"near".to_vec()));
    // Who has all the rights of the provider needs none to call it.
    sandbox.rights(&gui, &[holds]);
    assert_eq!(sandbox.ask(&gui, "near", "run"), Ok(b"near".to_vec()));
}

/// Without a word of the layer about a child's rights nothing is taken for harmless.
#[test]
fn unknown_rights_are_refused() {
    let sandbox = Sandbox::new("unknown");
    let (shop, gui) = (sandbox.child("shop"), sandbox.child("gui"));
    offer(&sandbox.host, &shop, &[open("run")], |_, _| ok(b""));
    let text = sandbox.ask(&gui, "shop", "run").expect_err("no right");
    assert!(text.ends_with("the right plugins.call.shop"), "{text}");
    sandbox.rights(&shop, &[]);
    assert_eq!(sandbox.ask(&gui, "shop", "run"), Ok(Vec::new()));
}
