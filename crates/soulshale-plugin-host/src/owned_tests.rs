//! Everything a plugin can register in the host goes when it stops, whichever way it stops.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_abi::audio::{AudioCategorySpec, AudioChannelSpec, AudioSpec, AudioVoiceState};
use soulshale_abi::commands::{self as cmd, permission_default};
use soulshale_abi::data::RegistryModifierSpec;
use soulshale_abi::events::{SubscribeSpec, event};
use soulshale_abi::hosting::{ChildPlugin, HangReport, HostedPlugin};
use soulshale_abi::interop::{ApiSpec, FunctionCall, FunctionSpec, function_access};
use soulshale_abi::network as net;
use soulshale_abi::players::ClickCallbackSpec;
use soulshale_abi::scheduler::TaskSpec;
use soulshale_abi::services::{
    EconomyResult, EconomySpec, GroupsListener, GroupsSpec, PlaceholderSpec, ProtectionAreaAnswer,
    ProtectionAreaQuery, ProtectionAreaSpec, ProtectionQuery, ProtectionSpec, service_priority,
};
use soulshale_abi::{
    self as abi, BlockPos, Bool, ByteSink, Bytes, Ctx, Items, ListSink, Status, Str, TextOut, Uuid,
    WorldHandle, size_of, status,
};

use crate::api::HostCall;
use crate::api::audio::AudioHost as _;
use crate::api::commands::CommandsHost as _;
use crate::api::data::DataHost as _;
use crate::api::entities::EntitiesHost as _;
use crate::api::events::EventsHost;
use crate::api::hosting::HostingHost as _;
use crate::api::interop::InteropHost as _;
use crate::api::lifecycle::LifecycleHost as _;
use crate::api::network::NetworkHost as _;
use crate::api::players::PlayersHost as _;
use crate::api::route::tests::plugin_named;
use crate::api::scheduler::SchedulerHost as _;
use crate::api::services::ServicesHost as _;
use crate::api::slots::SlotsHost as _;
use crate::lockcheck::{CheckedMutex, CheckedRwLock};
use crate::packets::{PacketInterest, PacketProtocol, Protocol};
use crate::{
    GlobalSnapshot, GlobalWrite, NoWorlds, Plugin, PluginHost, RUNNING, ServerHost, Settings,
    entry, http, loader, permissions,
};

/// The table of a service: nobody calls it.
static SERVICE: u32 = 4;

/// A permission everyone has.
const NODE: &str = "shop.use";

/// The entity whose removal is watched.
const WATCHED: u128 = 5;

struct TestProtocol;

impl PacketProtocol for TestProtocol {
    fn version(&self) -> i32 {
        1
    }

    fn names(&self, _state: u32, _direction: u32) -> &'static [&'static str] {
        &["ping", "pong"]
    }

    fn interest(&self, _wanted: &[PacketInterest]) {}
}

struct TestPort;

impl http::HttpPort for TestPort {
    fn set_wanted(&self, _wanted: bool) {}

    fn write(&self, _plugin: u32, _connection: u64, _data: &[u8]) -> Status {
        status::NOT_FOUND
    }

    fn close(&self, _plugin: u32, _connection: u64) -> Status {
        status::NOT_FOUND
    }

    fn drop_plugin(&self, _plugin: u32) {}
}

extern "C" fn event_handler(_: *mut c_void, _: Ctx, _: *mut abi::EventHeader) -> Status {
    status::OK
}

extern "C" fn packet(_: *mut c_void, _: Ctx, _: *mut net::PacketEvent) -> Status {
    status::OK
}

extern "C" fn transaction(_: *mut c_void, _: Ctx, _: *const net::TransactionEvent) -> Status {
    status::OK
}

extern "C" fn request(_: *mut c_void, _: Ctx, _: *const net::HttpEvent) -> Status {
    status::OK
}

extern "C" fn click(_: *mut c_void, _: Ctx, _: Uuid, _: Str) -> Status {
    status::OK
}

extern "C" fn task(_: *mut c_void, _: Ctx) -> Status {
    status::OK
}

extern "C" fn report(_: *mut c_void, _: *const ByteSink) {}

extern "C" fn modify(_: *mut c_void, _: Str, _: Str, _: Str, _: *const TextOut) -> Status {
    status::OK
}

extern "C" fn call(_: *mut c_void, _: Ctx, _: *const FunctionCall, _: *const ByteSink) -> Status {
    status::OK
}

extern "C" fn placeholder(_: *mut c_void, _: *const Uuid, _: Str, _: *const ByteSink) -> Status {
    status::OK
}

extern "C" fn has_account(_: *mut c_void, _: Uuid, _: *mut Bool) -> Status {
    status::OK
}

extern "C" fn create_account(_: *mut c_void, _: Uuid) -> Status {
    status::OK
}

extern "C" fn balance(_: *mut c_void, _: Uuid, _: Str, _: *mut f64) -> Status {
    status::OK
}

extern "C" fn change(
    _: *mut c_void,
    _: u32,
    _: Uuid,
    _: Uuid,
    _: Str,
    _: f64,
    _: *mut EconomyResult,
) -> Status {
    status::OK
}

extern "C" fn text(_: *mut c_void, _: u32, _: Str, _: f64, _: *const ByteSink) -> Status {
    status::OK
}

extern "C" fn groups(_: *mut c_void, _: *const Uuid, _: Str, _: *const ListSink<Str>) -> Status {
    status::OK
}

extern "C" fn group_value(
    _: *mut c_void,
    _: *const Uuid,
    _: Str,
    _: Str,
    _: u32,
    _: Str,
    _: *const ByteSink,
) -> Status {
    status::OK
}

extern "C" fn group_changed(_: *mut c_void, _: *const Uuid, _: Str) {}

extern "C" fn area_protection(
    _: *mut c_void,
    _: *const ProtectionAreaQuery,
    _: *mut ProtectionAreaAnswer,
) -> Status {
    status::OK
}

extern "C" fn protection(_: *mut c_void, _: *const ProtectionQuery, _: *mut u32) -> Status {
    status::OK
}

extern "C" fn permission(_: *mut c_void, _: Uuid, _: Str, _: *mut u32) -> Status {
    status::OK
}

extern "C" fn audio_open(_: *mut c_void, _: *const AudioChannelSpec, _: *mut u64) -> Status {
    status::OK
}

extern "C" fn audio_update(_: *mut c_void, _: u64, _: *const AudioChannelSpec) -> Status {
    status::OK
}

extern "C" fn audio_target(_: *mut c_void, _: u64, _: Uuid, _: Bool) -> Status {
    status::OK
}

extern "C" fn audio_frame(_: *mut c_void, _: u64, _: u32, _: Bytes, _: u32) -> Status {
    status::OK
}

extern "C" fn audio_close(_: *mut c_void, _: u64) {}

extern "C" fn audio_codec_open(_: *mut c_void, _: u32, _: u32, _: *mut u64) -> Status {
    status::OK
}

extern "C" fn audio_codec(_: *mut c_void, _: u64, _: Bytes, _: *const ByteSink) -> Status {
    status::OK
}

extern "C" fn audio_category(_: *mut c_void, _: *const AudioCategorySpec) -> Status {
    status::OK
}

extern "C" fn audio_category_remove(_: *mut c_void, _: Str) -> Status {
    status::OK
}

extern "C" fn audio_state(_: *mut c_void, _: Uuid, _: *mut AudioVoiceState) -> Status {
    status::OK
}

extern "C" fn execute(
    _: *mut c_void,
    _: Ctx,
    _: *const cmd::CommandInvocation,
    _: *mut i32,
) -> Status {
    status::OK
}

/// The numbers of the plugin data the host dropped.
static DROPPED: CheckedMutex<BTreeSet<usize>> = CheckedMutex::new("test.dropped", BTreeSet::new());

extern "C" fn free(user: *mut c_void) {
    let first = DROPPED.lock().expect("no panic").insert(user.addr());
    assert!(first, "dropped twice");
}

/// The plugin data of each kind of registration: a number instead of a pointer to something.
#[derive(Default)]
struct Registered(Vec<(&'static str, usize)>);

impl Registered {
    /// The data of a registration of the kind `what`.
    fn user(&mut self, what: &'static str) -> *mut c_void {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let data = NEXT.fetch_add(1, Ordering::Relaxed);
        self.0.push((what, data));
        std::ptr::without_provenance_mut(data)
    }
}

impl Registered {
    fn all(&self) -> Vec<&'static str> {
        self.0.iter().map(|(what, _)| *what).collect()
    }

    /// The kinds the host still holds.
    fn left(&self) -> Vec<&'static str> {
        let dropped = DROPPED.lock().expect("no panic");
        let there = self.0.iter().filter(|(_, data)| !dropped.contains(data));
        there.map(|(what, _)| *what).collect()
    }
}

/// Registers one of everything for `plugin`.
#[allow(clippy::too_many_lines, reason = "one entry per kind")]
fn register(host: &PluginHost, plugin: &Arc<Plugin>) -> Registered {
    let mut r = Registered::default();
    let on = HostCall {
        inner: &host.inner,
        plugin,
    };
    let drop = Some(free as abi::DropFn);
    let priority = service_priority::NORMAL;
    let handler = SubscribeSpec {
        size: size_of::<SubscribeSpec>(),
        kind: event::PLAYER_CHAT,
        priority: 0,
        flags: 0,
        run: event_handler,
        drop,
        user: r.user("event handler"),
    };
    EventsHost::subscribe(&on, &handler).expect("an event handler");
    on.watch_removal(Uuid::from_u128(WATCHED), true)
        .expect("a watch");
    net_registrations(&on, &mut r);
    on.click_callback(&ClickCallbackSpec {
        size: size_of::<ClickCallbackSpec>(),
        run: click,
        drop,
        user: r.user("click callback"),
        uses: 0,
        ttl_seconds: 0,
        player: Uuid::NIL,
    })
    .expect("a click callback");
    on.schedule(&TaskSpec {
        size: size_of::<TaskSpec>(),
        owner: abi::Owner {
            kind: abi::owner::GLOBAL,
            world: WorldHandle::NONE,
            pos: BlockPos { x: 0, y: 0, z: 0 },
            entity: Uuid::NIL,
        },
        delay_ticks: 5,
        period_ticks: 5,
        run: task,
        drop,
        user: r.user("task"),
        retired: None,
        flags: 0,
    })
    .expect("a task");
    on.set_hang_report(Some(&HangReport {
        size: size_of::<HangReport>(),
        write: report,
        drop,
        user: r.user("hang report"),
    }))
    .expect("a hang report");
    on.modify_registry(&RegistryModifierSpec {
        size: size_of::<RegistryModifierSpec>(),
        registry: Str::new("minecraft:enchantment"),
        entry: Str::EMPTY,
        run: modify,
        drop,
        user: r.user("registry change"),
    })
    .expect("a registry change");
    let function = FunctionSpec {
        size: size_of::<FunctionSpec>(),
        access: function_access::OPEN,
        flags: 0,
        name: Str::new("run"),
    };
    on.offer(&ApiSpec {
        size: size_of::<ApiSpec>(),
        identity: 0,
        name: Str::new(plugin.id()),
        major: 1,
        minor: 0,
        later: abi::owner::GLOBAL,
        functions: Items::new(&[function]),
        run: call,
        drop,
        user: r.user("functions for other plugins"),
    })
    .expect("functions");
    on.placeholder_register(&PlaceholderSpec {
        size: size_of::<PlaceholderSpec>(),
        priority,
        namespace: Str::new("shop"),
        user: r.user("placeholders"),
        drop,
        resolve: placeholder,
    })
    .expect("placeholders");
    on.economy_register(&EconomySpec {
        size: size_of::<EconomySpec>(),
        priority,
        fractional_digits: 2,
        user: r.user("economy"),
        drop,
        has_account,
        create_account,
        balance,
        change,
        text,
    })
    .expect("an economy");
    on.groups_register(&GroupsSpec {
        size: size_of::<GroupsSpec>(),
        priority,
        user: r.user("groups"),
        drop,
        list: groups,
        value: group_value,
    })
    .expect("groups");
    on.groups_listen(&GroupsListener {
        size: size_of::<GroupsListener>(),
        user: r.user("groups listener"),
        drop,
        changed: group_changed,
    })
    .expect("a groups listener");
    on.protection_register(&ProtectionSpec {
        size: size_of::<ProtectionSpec>(),
        priority,
        user: r.user("protection"),
        drop,
        check: protection,
    })
    .expect("a protection");
    on.protection_area_register(&ProtectionAreaSpec {
        size: size_of::<ProtectionAreaSpec>(),
        user: r.user("protection of areas"),
        drop,
        check: area_protection,
    })
    .expect("a protection of areas");
    on.provider_register(&AudioSpec {
        size: size_of::<AudioSpec>(),
        priority,
        distance: 48.0,
        user: r.user("audio"),
        drop,
        open: audio_open,
        update: audio_update,
        target: audio_target,
        frame: audio_frame,
        close: audio_close,
        codec_open: audio_codec_open,
        codec: audio_codec,
        category: audio_category,
        category_remove: audio_category_remove,
        state: audio_state,
    })
    .expect("audio");
    without_data(&on);
    r
}

fn net_registrations(on: &HostCall<'_>, r: &mut Registered) {
    let drop = Some(free as abi::DropFn);
    let listener = net::PacketSpec {
        size: size_of::<net::PacketSpec>(),
        direction: net::packet_direction::CLIENTBOUND,
        state: net::packet_state::PLAY,
        id: net::packet_id::ANY,
        priority: 0,
        flags: 0,
        run: packet,
        drop,
        user: r.user("packet listener"),
        filter: Bytes::new(&[]),
    };
    let packets = &on.inner.packets;
    packets
        .add(on.plugin, &listener)
        .expect("a packet listener");
    on.subscribe_transactions(&net::TransactionSpec {
        size: size_of::<net::TransactionSpec>(),
        run: transaction,
        drop,
        user: r.user("transaction handler"),
    })
    .expect("a transaction handler");
    on.subscribe_http(&net::HttpSpec {
        size: size_of::<net::HttpSpec>(),
        run: request,
        drop,
        user: r.user("HTTP handler"),
    })
    .expect("an HTTP handler");
}

/// Registers what has no data of the plugin: [`left_without_data`] looks for it.
fn without_data(on: &HostCall<'_>) {
    on.register_channel("shop:sync").expect("a channel");
    on.provide_service("shop.prices", 1, std::ptr::from_ref(&SERVICE).cast())
        .expect("a service");
    on.find_service("bank.accounts").expect("the service");
    on.permissions(permission, std::ptr::null_mut())
        .expect("the permission provider");
    on.register_permission(NODE, permission_default::TRUE)
        .expect("a permission");
    on.set_hosted(&[HostedPlugin {
        size: size_of::<HostedPlugin>(),
        enabled: 1,
        group: Str::EMPTY,
        name: Str::new("Hosted"),
        version: Str::new("1"),
        description: Str::EMPTY,
        authors: Str::EMPTY,
        website: Str::EMPTY,
    }])
    .expect("a hosted plugin");
    on.open_identity("Hosted Two").expect("an identity");
    on.keep_awake(true).expect("it holds the server awake");
    let inner = on.inner;
    let translations = &inner.packets.translations;
    let added = translations.register(on.plugin.local, "en_us", br#"{"shop.sold": "Sold"}"#);
    assert!(added.is_ok_and(|changed| changed));
    let child = ChildPlugin {
        size: size_of::<ChildPlugin>(),
        id: Str::new("child"),
        name: Str::new("child"),
        version: Str::new("1"),
        description: Str::EMPTY,
        authors: Str::EMPTY,
        website: Str::EMPTY,
        group: Str::EMPTY,
        flags: 0,
        sha256: Str::EMPTY,
    };
    on.add_child(&child).expect("a child plugin");
    let nodes = [cmd::CommandNode {
        parent: cmd::node_index::ROOT,
        kind: cmd::node::LITERAL,
        name: Str::new("shop"),
        arg_type: 0,
        has_min: 0,
        min: 0.0,
        has_max: 0,
        max: 0.0,
        level: 0,
        permission: Str::EMPTY,
        executes: 1,
        suggests: 0,
    }];
    let command = cmd::CommandSpec {
        size: size_of::<cmd::CommandSpec>(),
        nodes: Items::new(&nodes),
        execute,
        suggest: None,
        user: std::ptr::null_mut(),
        flags: 0,
        registries: Items::EMPTY,
    };
    inner
        .commands
        .register(inner, on.plugin, &command)
        .expect("a command");
}

/// What of [`without_data`] the plugin with the number `local` still has.
fn left_without_data(host: &PluginHost, local: u32) -> Vec<&'static str> {
    fn any<T>(list: &CheckedRwLock<Vec<T>>, own: impl Fn(&T) -> bool) -> bool {
        let list = list.read().unwrap_or_else(PoisonError::into_inner);
        list.iter().any(own)
    }
    let inner = &host.inner;
    let users = inner.service_users.lock();
    let users = users.unwrap_or_else(PoisonError::into_inner);
    let provider = inner.permission.read();
    let provider = provider.unwrap_or_else(PoisonError::into_inner);
    let is_child = |p: &Arc<Plugin>| p.parent.as_ref().is_some_and(|q| q.local == local);
    [
        ("channel", any(&inner.channels, |(p, _)| *p == local)),
        ("service", any(&inner.services, |s| s.plugin == local)),
        ("use of a service", users.iter().any(|u| u.user == local)),
        (
            "permission provider",
            provider.as_ref().is_some_and(|p| p.plugin == local),
        ),
        (
            "permission",
            permissions::registered_default(inner, NODE, false).is_some(),
        ),
        ("hosted plugin", any(&inner.hosted, |(p, _)| *p == local)),
        ("identity", inner.is_hosted_id("hosted_two")),
        ("hold awake", host.holds_awake()),
        ("translation", host.english_pattern("shop.sold").is_some()),
        ("removal watch", inner.events.removal_watch.watched(WATCHED)),
        (
            "child plugin",
            any(&inner.plugins, |p| {
                is_child(p) && !p.removed.load(Ordering::Acquire)
            }),
        ),
        (
            "command",
            host.command_trees().iter().any(|t| t.plugin == "shop"),
        ),
    ]
    .into_iter()
    .filter_map(|(what, there)| there.then_some(what))
    .collect()
}

/// A host with the plugin `shop`, which registered one of everything, and the server.
fn shop(name: &str) -> (PluginHost, Arc<Plugin>, Registered, Arc<GlobalSnapshot>) {
    let dir = std::env::temp_dir().join(format!("soulshale-owned-{name}-{}", std::process::id()));
    let settings = Settings {
        packet_protocol: Some(Protocol(Arc::new(TestProtocol))),
        http_port: Some(http::HttpPortRef(Arc::new(TestPort))),
        data_registries: vec!["minecraft:enchantment".to_owned()],
        ..Settings::default()
    };
    let host = PluginHost::new(dir.clone(), settings);
    let server = Arc::new(GlobalSnapshot::new());
    host.set_server(Arc::clone(&server) as Arc<dyn ServerHost>);
    let bank = plugin_named(&host, "bank", None);
    let mut plugins = host.inner.plugins.write().expect("the plugins");
    plugins.push(Arc::new(Plugin {
        data_dir: dir.join("shop"),
        ..Plugin::new(
            loader::Manifest {
                id: "shop".to_owned(),
                name: "shop".to_owned(),
                ..bank.manifest.clone()
            },
            (bank.local + 1, bank.abi_id + 1),
            PathBuf::new(),
            String::new(),
            entry::Entry::child(0),
        )
    }));
    drop(plugins);
    let shop = host.inner.native("shop").expect("the plugin");
    let bank = HostCall {
        inner: &host.inner,
        plugin: &bank,
    };
    bank.provide_service("bank.accounts", 1, std::ptr::from_ref(&SERVICE).cast())
        .expect("a service");
    let registered = register(&host, &shop);
    host.inner.phase.store(RUNNING, Ordering::Release);
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(registered.left(), registered.all());
    assert_eq!(left_without_data(&host, shop.local).len(), 12);
    (host, shop, registered, server)
}

/// What a plugin's new build or its next `load` finds of what it registered before: nothing,
/// here and in the server.
fn assert_clean(host: &PluginHost, shop: &Plugin, r: &Registered, server: &GlobalSnapshot) {
    assert_eq!(r.left(), [""; 0]);
    assert_eq!(left_without_data(host, shop.local), [""; 0]);
    let told =
        |w: &GlobalWrite| matches!(w, GlobalWrite::PluginDisabled { plugin } if plugin == "shop");
    assert!(server.take_writes().iter().any(told), "the server is told");
}

fn package(shop: &Plugin) -> loader::Package {
    loader::Package {
        path: PathBuf::new(),
        manifest: shop.manifest.clone(),
        library: PathBuf::new(),
        sha256: String::new(),
    }
}

#[test]
fn a_reload_leaves_nothing_of_the_old_build() {
    let (host, shop, registered, server) = shop("reload");
    let replaced = host.replace(&shop, &package(&shop), entry::Entry::child(0));
    assert_eq!(replaced, Ok(()));
    assert!(host.plugins().iter().any(|p| p == "shop"));
    assert_clean(&host, &shop, &registered, &server);
}

#[test]
fn a_failed_reload_leaves_nothing_of_either_build() {
    let (host, shop, registered, server) = shop("failed-reload");
    let replaced = host.replace(&shop, &package(&shop), entry::Entry::failing());
    assert!(replaced.is_err_and(|e| e.contains("load failed")));
    assert!(!host.plugins().iter().any(|p| p == "shop"));
    assert_clean(&host, &shop, &registered, &server);
}

#[test]
fn a_plugin_that_is_turned_off_leaves_nothing() {
    let (host, shop, registered, server) = shop("off");
    host.inner.unload(&shop);
    assert_clean(&host, &shop, &registered, &server);
}

/// It keeps what the server reads once at its start.
#[test]
fn a_restart_leaves_only_what_the_server_read_at_its_start() {
    let (host, shop, mut registered, server) = shop("restart");
    host.restart("shop", &mut NoWorlds).expect("it restarts");
    assert_eq!(registered.left(), ["registry change"]);
    registered.0.retain(|(what, _)| *what != "registry change");
    assert_clean(&host, &shop, &registered, &server);
}
