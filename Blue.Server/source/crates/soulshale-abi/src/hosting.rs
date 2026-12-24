//! `soulshale.hosting`: for plugins that host other plugins (a layer for plugins of other
//! server software). Ordinary plugins have no use for it.

use super::prelude::*;

decl! {
    types {
        /// Since 1.2. Writes a plugin's report about a hang into `sink` (see
        /// `set_hang_report`).
        pub type HangReportFn = unsafe extern "C" fn(user: *mut c_void, sink: *const ByteSink);
        /// Since 1.4. A step of a wait for a lock (see [`HostedLock`]): 1 when it did what it is
        /// for, else 0.
        pub type HostedLockFn = unsafe extern "C" fn(user: *mut c_void) -> Bool;
    }
    consts {
        /// Limits of hosting.
        pub mod hosting_limits: u32 {
            /// The most entries one `set_hosted` call reports.
            MAX_HOSTED_PLUGINS = 4096,
            /// Since 1.5. The most rights of a child (`set_child_rights`), each of at most 128
            /// bytes.
            MAX_CHILD_RIGHTS = 1024,
        }
        /// Since 1.1. States of a child plugin (`set_child_state`).
        pub mod child_state: u32 {
            /// Added and loading: it may register commands, handlers, permissions and the
            /// other things a plugin registers in `load`.
            LOADING = 0,
            /// Running: as a native plugin after `load`.
            ENABLED = 1,
            /// Disabled: its handlers, tasks and commands are skipped, its calls refused with
            /// [`status::DISABLED`]; `/plugins` lists it as disabled.
            DISABLED = 2,
            /// Since 1.3. Crashed, but its event handlers are still called, because its hosting
            /// plugin answers them in its place (it cancels the events the child guards). It
            /// counts as not running: `/plugins` lists it as disabled, and `plugins.required`
            /// lets only operators join.
            CRASHED = 3,
        }
        /// Since 1.4. How a wait for a lock ended (`wait_lock`).
        pub mod lock_wait: u32 {
            /// The thread has the lock: the last `try_lock` took it.
            TAKEN = 0,
            /// The thread holding the lock ran the call (`call`) under it. The waiting thread
            /// does not have the lock and must not make the call.
            RAN = 1,
            /// The lock never comes free while this thread waits: its holder waits for this
            /// thread, and `call` cannot run there. The call has to fail. A handler that
            /// protects something cancels its event. Also when another thread has it and this
            /// one is in a call that must not wait (`call_flag::NO_WAIT` of `soulshale.interop`).
            REFUSED = 2,
        }
    }
    structs {
        /// A plugin another plugin hosts, for `/plugins`, `/version <plugin>` and Query. The host
        /// copies every string; names, versions, groups and websites are at most 256 bytes,
        /// descriptions and authors 4 KiB.
        pub struct HostedPlugin {
            /// Size of this record in bytes.
            pub size: u32,
            /// 1 when the hosted plugin is enabled.
            pub enabled: Bool,
            /// The section `/plugins` lists it under.
            pub group: Str,
            /// Its name.
            pub name: Str,
            /// Its version.
            pub version: Str,
            /// Its description; may be empty.
            pub description: Str,
            /// Its authors, separated by `, `; may be empty.
            pub authors: Str,
            /// Its website; may be empty.
            pub website: Str,
        }
        /// Since 1.1. A plugin a plugin runs inside itself (`add_child`). The host copies
        /// every string, with the limits of [`HostedPlugin`].
        pub struct ChildPlugin {
            /// Size of this record in bytes.
            pub size: u32,
            /// Its id: unique among all plugins, `a-z`, `0-9`, `_` and `-`, at most 64 bytes.
            pub id: Str,
            /// Its name.
            pub name: Str,
            /// Its version.
            pub version: Str,
            /// Its description; may be empty.
            pub description: Str,
            /// Its authors, separated by `, `; may be empty.
            pub authors: Str,
            /// Its website; may be empty.
            pub website: Str,
            /// The section `/plugins` lists it under (`WASM`); empty: with the native plugins.
            pub group: Str,
            /// Bits of [`plugin_flag`](crate::plugin_flag) for its calls (`REGION_SAFE`).
            pub flags: u32,
            /// The SHA-256 of its code as lowercase hex, for crash reports; may be empty.
            pub sha256: Str,
        }
        /// Since 1.2. What a plugin tells when the server hangs (`set_hang_report`).
        pub struct HangReport {
            /// Size of this record in bytes.
            pub size: u32,
            /// Writes the report as UTF-8 text into the sink.
            pub write: HangReportFn,
            /// Frees `user` when the report is replaced, cleared or the plugin removed.
            pub drop: Option<DropFn>,
            /// Passed to `write` and `drop`.
            pub user: *mut c_void,
        }
        /// Since 1.4. A lock of a hosting plugin a thread found held (`wait_lock`).
        pub struct HostedLock {
            /// Size of this record in bytes.
            pub size: u32,
            /// The context of the callback that needs the lock; null for none.
            pub ctx: Ctx,
            /// The lock's holder: the `lock_token` of the thread that holds it, 0 while it is
            /// free. The host reads it atomically; it names the lock for `wake_lock`.
            pub holder: *const u64,
            /// Takes the lock for the calling thread if it is free, without waiting.
            pub try_lock: HostedLockFn,
            /// Makes the call that needs the lock, on the thread that holds it, nested in the
            /// call that waits there; 0 without having done anything when it cannot run there.
            /// Null: it never can.
            pub call: Option<HostedLockFn>,
            /// Passed to `try_lock` and `call`.
            pub user: *mut c_void,
        }
        /// Since 1.5. What a child plugin may do beyond an ordinary sandboxed one
        /// (`set_child_rights`): the host decides by it which functions of other plugins the
        /// child may call (`soulshale.interop`).
        pub struct ChildRights {
            /// Size of this record in bytes.
            pub size: u32,
            /// The dangerous rights the child has, by their names (`commands.console`). Among
            /// them `plugins.call.<id>`: it may call every function of the plugin `<id>`.
            pub rights: Items<Str>,
            /// The command that gives a child a right when the child's id and the right follow
            /// (`/wasm grant`): refusals tell it to the operator. At most 64 bytes; empty: none.
            pub grant: Str,
        }
    }
}

interface! {
    /// For plugins that host other plugins.
    ///
    /// Since 1.1 a plugin can run plugins inside itself as **child plugins** of their own
    /// identity: the host treats a child as a plugin for everything it attributes (time in
    /// `/soulshale profile`, crash and error state, `/plugins`, the registrations it makes with
    /// its id) and drops what it registered when it is removed. The hosting plugin calls into
    /// the host with the child's id and passes the contexts the host hands to the child's
    /// callbacks; it runs the child's lifecycle itself.
    pub interface Hosting = "soulshale.hosting" (1, 5), export soulshale_hosting {
        /// Replaces the plugins this plugin hosts (at most
        /// [`hosting_limits::MAX_HOSTED_PLUGINS`]; none clears them), from any thread. On
        /// [`status::INVALID_ARGUMENT`] (bad UTF-8, too long, too many) the previous list stays.
        fn set_hosted(plugin: PluginId, plugins: Items<HostedPlugin>) [host];
        /// The path of Mojang's server jar of this Minecraft version, checked against the
        /// pinned SHA-1; downloaded into the server's cache first when needed, which blocks
        /// (call it from `load` or a background thread, never from a tick).
        /// [`status::ERROR`] when the jar cannot be had.
        fn vanilla_server_jar(plugin: PluginId) -> Str [host];
        /// Reserves `count` (1 to 2^20) consecutive network entity ids from the server's
        /// counter and writes the first: ids for entities that exist only in packets a plugin
        /// sends, so they never collide with the server's own. From any thread.
        fn reserve_entity_ids(plugin: PluginId, count: u32) -> i32 [global];
        /// Since 1.1. Adds a child plugin in the state [`child_state::LOADING`] and writes its
        /// id; at most [`hosting_limits::MAX_HOSTED_PLUGINS`] per plugin, from any thread. Its
        /// data folder is `<data_dir>/<id>/` of the hosting plugin. [`status::INVALID_ARGUMENT`]
        /// for a bad or used id.
        fn add_child(plugin: PluginId, child: In<ChildPlugin>) -> PluginId [host];
        /// Since 1.1. Removes a child: calls that are running finish first, then its handlers,
        /// tasks, packet listeners, services and commands are dropped as at an unload (queued
        /// tasks never run) and its id is refused from then on. The hosting plugin's removal
        /// removes its children.
        fn remove_child(plugin: PluginId, child: PluginId) [host];
        /// Since 1.1. Changes the state of a child ([`child_state`]).
        fn set_child_state(plugin: PluginId, child: PluginId, state: u32) [host];
        /// Since 1.2. Sets the plugin's hang report, which replaces its earlier one (whose
        /// `drop` runs); null clears it. From any thread. When the server stops responding, the
        /// watchdog asks every report on a thread of its own at each early warning and at the
        /// hard limit (`max-tick-time`) and logs the text (also into the crash details at the
        /// hard limit): e.g. the thread dump of a runtime the plugin hosts.
        ///
        /// `write` runs while the server's threads may hang with locks held: it may only write
        /// into `sink`, which is valid during the call; every host function called from it
        /// fails with [`status::WRONG_OWNER`]. The host waits at most 3 seconds for all reports
        /// and keeps the first MiB of each; a report still running when the next is due is not
        /// asked again meanwhile. `drop` may run on any thread, after the last `write` returned.
        fn set_hang_report(plugin: PluginId, report: Opt<HangReport>) [host];
        /// Since 1.4. The calling thread's identity for a lock's holder: never 0, the same as
        /// long as the thread lives.
        fn lock_token(plugin: PluginId) -> u64 [host];
        /// Since 1.4. Waits for a lock of the hosting plugin that another thread holds, as the
        /// host waits for the lock of a serialized plugin, and writes how the wait ended
        /// ([`lock_wait`]). Only for a held lock: a free one is taken without the host.
        ///
        /// A lock held during calls into the host needs this wait, or the server can hang: the
        /// holder may wait for the world the waiting thread is in, or for the lock of a plugin
        /// it is in. The wait lends that world, and where that does not help the holder runs
        /// `call`. Of two threads that wait for each other at least one goes on.
        fn wait_lock(plugin: PluginId, lock: In<HostedLock>) -> u32 [host];
        /// Since 1.4. Wakes the threads waiting for the lock with this [`HostedLock::holder`],
        /// after it was set free. Not needed while no thread is in `wait_lock` for it.
        fn wake_lock(plugin: PluginId, holder: Ptr) [host];
        /// Since 1.5. Gives a plugin this one hosts itself (`set_hosted`) an identity for
        /// `soulshale.interop` and `events.publish`: its APIs, calls and events then carry its
        /// name instead of the hosting plugin's. Its id is `name` in lower case with every
        /// character but `a-z`, `0-9`, `_` and `-` as `_` (`My Shop` is `my_shop`), at most 64.
        /// Writes a number above 0. [`status::INVALID_ARGUMENT`] when another plugin has that
        /// id (the console tells it). Child plugins need none: they have an id of their own.
        fn open_identity(plugin: PluginId, name: Str) -> u32 [host];
        /// Since 1.5. Ends an identity when its plugin is disabled: its APIs are withdrawn and
        /// its open calls get no reply any more.
        fn close_identity(plugin: PluginId, identity: u32) [host];
        /// Since 1.5. Tells the host the rights of a child, replacing what it was told before.
        /// Until then the child has none, and no other child may call its functions.
        fn set_child_rights(plugin: PluginId, child: PluginId, rights: In<ChildRights>) [host];
    }
}

unit!(Hosting);
