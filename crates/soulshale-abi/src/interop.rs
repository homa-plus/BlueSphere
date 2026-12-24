//! `soulshale.interop`: plugins of every kind (native, sandboxed, hosted) call each other's own
//! functions. A plugin offers an **API** under its own id (`shop`, `shop:orders`): named
//! functions with a version. The host finds it, passes the bytes of a request to it and the
//! bytes of its answer back; what they mean is between the plugins (the SDKs write CBOR). No
//! pointer of one plugin ever reaches another, so either side may go away or be reloaded at any
//! time.
//!
//! There are two kinds of calls. `call` runs the function on the calling thread and gives its
//! answer at once; the function may touch what the caller's context owns. `call_later` runs it
//! as a task of the provider and hands the answer to a callback of the caller, exactly once.
//!
//! # What an error means
//!
//! Every status the host answers itself says that the function **did not run**, but
//! [`interop_status::UNCLEAR`]: the provider failed in the middle, what it was asked to do may
//! have happened. A provider keeps the same promise: it answers `BUSY`, `DENIED`, `DISABLED`,
//! `NOT_FOUND`, `LIMIT`, `INVALID_ARGUMENT` or `WRONG_PHASE` only when it did nothing, and
//! [`status::ERROR`] otherwise. The host never makes a call twice.
//!
//! # A thread somebody waits for
//!
//! The host refuses a `call` that would wait for itself, as far as it sees who waits for whom. It
//! does not see a thread that waits inside a plugin (it joins another thread or waits for a
//! future) while it holds a serialized plugin's lock. When the thread it waits for calls a
//! function that needs this lock, both wait forever. Such a call says [`call_flag::NO_WAIT`].
//!
//! # No handles across the boundary
//!
//! Handles of item stacks, containers, worlds and the like mean nothing to another plugin; they
//! are not translated. An item travels as data, so as a **copy**: who hands one over removes it
//! on its side first.
//!
//! # Who may call what
//!
//! Each function is open or restricted ([`function_access`]); one whose provider does not say is
//! restricted. That concerns sandboxed callers only (child plugins, `hosting.add_child`): a
//! restricted function needs the right `plugins.call.<id of the provider>`, and so does an open
//! one of a sandboxed provider that has a right its caller lacks (`hosting.set_child_rights`).

use super::prelude::*;

decl! {
    types {
        /// Runs a function of an API ([`ApiSpec::run`]). `ctx` is valid for the call: in a
        /// [`Interop::call`] it owns what the caller's context owned, in a
        /// [`Interop::call_later`] it is the one of a task on [`ApiSpec::later`]. Writes the
        /// answer to `answer` and returns [`status::OK`]; or an error, and what was written is
        /// its text (UTF-8) for the caller. [`interop_status::PENDING`] when it answers later
        /// ([`Interop::answer`]; only for a call with [`call_flag::LATER`]).
        pub type FunctionFn = unsafe extern "C" fn(
            user: *mut c_void,
            ctx: Ctx,
            call: *const FunctionCall,
            answer: *const ByteSink,
        ) -> Status;
        /// Takes the answer to a `call_later` ([`ReplySpec::run`]).
        pub type ReplyFn =
            unsafe extern "C" fn(user: *mut c_void, ctx: Ctx, reply: *const CallReply) -> Status;
    }
    consts {
        /// Results of calls between plugins, beside those of [`status`].
        pub mod interop_status: Status {
            /// The function did not run: its plugin is in a call that waits for this one, or it
            /// cannot run where the caller is. The caller may try again, from a task or with
            /// `call_later`.
            BUSY = 13,
            /// The provider failed in the middle of the call, went away before it answered or
            /// answered too much: what it was asked to do **may have happened**. Trying again
            /// may do it twice.
            UNCLEAR = 14,
            /// Only from a [`FunctionFn`]: the answer comes with `answer`.
            PENDING = 15,
        }
        /// Whether sandboxed plugins may call a function ([`FunctionSpec::access`]).
        pub mod function_access: u32 {
            /// The provider did not say: as [`function_access::RESTRICTED`].
            UNSAID = 0,
            /// Every plugin may call it. Only for what gives a caller no power: it reads what
            /// everyone may know, or does what the caller could do itself.
            OPEN = 1,
            /// A sandboxed plugin needs the right `plugins.call.<id of the provider>`.
            RESTRICTED = 2,
        }
        /// Flags of a function ([`FunctionSpec::flags`]).
        pub mod function_flag: u32 {
            /// It may run while its plugin is already in a call: on the same thread (it called
            /// a plugin that calls it back), or, for a `serialized` plugin, nested in the call
            /// of the thread that holds its lock. Without it such a call ends with
            /// [`interop_status::BUSY`].
            NESTED = 1,
            /// It is safe to run on several threads at once: a `serialized` plugin's lock is
            /// not taken, and a native plugin's function also runs in world generation, where
            /// every other one ends with [`interop_status::BUSY`].
            CONCURRENT = 2,
        }
        /// Flags of a call ([`FunctionCall::flags`], [`CallRequest::flags`]).
        pub mod call_flag: u32 {
            /// It was made with `call_later`: the function may answer later
            /// ([`interop_status::PENDING`]).
            LATER = 1,
            /// Since 1.1. It never waits for a plugin: when another thread is in a `serialized`
            /// plugin whose function it needs, it ends with [`interop_status::BUSY`] and the
            /// function did not run. That also holds for every `call` made on this thread while
            /// the function runs, whichever plugin makes it, and for `events.publish` and
            /// `events.fire` there (`BUSY`: nobody heard the event). The function gets the flag
            /// too: it must not wait for other threads either, which the host cannot see to.
            /// `call_later` never waits and ignores it.
            NO_WAIT = 2,
        }
        /// The kinds of plugins.
        pub mod plugin_kind: u32 {
            /// A native plugin.
            NATIVE = 1,
            /// A child plugin of a hosting plugin (`hosting.add_child`), which runs in a
            /// sandbox.
            SANDBOXED = 2,
            /// A plugin another plugin hosts (`hosting.open_identity`), without a sandbox.
            HOSTED = 3,
        }
        /// Limits of calls between plugins; beyond them [`status::LIMIT`].
        pub mod interop_limits: u32 {
            /// The most bytes of a request, of an answer and of an event published with
            /// `events.publish`.
            MAX_DATA = 0x10_0000,
            /// The most APIs one plugin offers at once.
            MAX_APIS = 64,
            /// The most functions of an API.
            MAX_FUNCTIONS = 256,
            /// The most open `call_later` calls of one plugin.
            MAX_PENDING = 1024,
            /// The most bytes of the requests and answers of one plugin's open calls.
            MAX_PENDING_BYTES = 0x100_0000,
            /// Seconds until an open `call_later` is given up.
            TIMEOUT_SECONDS = 30,
        }
    }
    structs {
        /// A function of an API ([`ApiSpec::functions`]).
        pub struct FunctionSpec {
            /// Size of this record in bytes; the elements of the array are so far apart.
            pub size: u32,
            /// One of [`function_access`]; anything unknown counts as restricted.
            pub access: u32,
            /// Bits of [`function_flag`].
            pub flags: u32,
            /// Its name: 1 to 64 ASCII letters, digits, `_`, `-` and `.`; once per API.
            pub name: Str,
        }
        /// An API to offer (`offer`).
        pub struct ApiSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// The hosted plugin that offers it (`hosting.open_identity`); 0: the plugin itself.
            pub identity: u32,
            /// The id of the plugin that offers it, alone or followed by `:` and 1 to 64
            /// characters of `a-z`, `0-9`, `_`, `-` and `.` (`shop`, `shop:orders`).
            pub name: Str,
            /// The major version: another one is another API, and both may stand side by side.
            pub major: u32,
            /// The minor version: functions and fields were added.
            pub minor: u32,
            /// The owner whose tasks run the functions for `call_later`: [`owner::GLOBAL`],
            /// [`owner::EXCLUSIVE`] or [`owner::BACKGROUND`].
            pub later: u32,
            /// The functions.
            pub functions: Items<FunctionSpec>,
            /// Runs them.
            pub run: FunctionFn,
            /// Frees `user` once the API is gone and no call runs in it.
            pub drop: Option<DropFn>,
            /// Passed to `run` and `drop`.
            pub user: *mut c_void,
        }
        /// A call, as the provider gets it. The host filled in who calls; no plugin can pretend
        /// to be another one.
        pub struct FunctionCall {
            /// Size of this record in bytes.
            pub size: u32,
            /// Bits of [`call_flag`].
            pub flags: u32,
            /// The index of the function in [`ApiSpec::functions`].
            pub function: u32,
            /// What kind of plugin calls, one of [`plugin_kind`].
            pub caller_kind: u32,
            /// The call for `answer`; 0 without [`call_flag::LATER`].
            pub call: u64,
            /// The id of the plugin that calls.
            pub caller: Str,
            /// The request.
            pub data: Bytes,
        }
        /// What to call (`call`, `call_later`).
        pub struct CallRequest {
            /// Size of this record in bytes.
            pub size: u32,
            /// The hosted plugin that calls (`hosting.open_identity`); 0: the plugin itself.
            pub identity: u32,
            /// The function, from `find`.
            pub function: u64,
            /// The request, copied by `call_later`.
            pub data: Bytes,
            /// Since 1.1. For `call`: [`call_flag::NO_WAIT`] or 0.
            pub flags: u32,
        }
        /// Who takes the answer to a `call_later`.
        pub struct ReplySpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Where `run` runs. When its world is unloaded by then it runs on the global
            /// owner; when its entity is gone, where a task's `retired` runs.
            pub owner: Owner,
            /// Takes the answer.
            pub run: ReplyFn,
            /// Frees `user` after `run`, or without it when the calling plugin went away.
            pub drop: Option<DropFn>,
            /// Passed to `run` and `drop`.
            pub user: *mut c_void,
        }
        /// The answer to a `call_later`.
        pub struct CallReply {
            /// Size of this record in bytes.
            pub size: u32,
            /// How the call ended, as the status of a `call`.
            pub status: Status,
            /// The call, as `call_later` wrote it.
            pub call: u64,
            /// The answer; empty after a failure.
            pub data: Bytes,
            /// The text of the failure; empty after a success.
            pub error: Str,
        }
        /// A function of an API in the directory ([`ApiInfo::functions`]).
        pub struct FunctionInfo {
            /// Size of this record in bytes; the elements of the array are so far apart.
            pub size: u32,
            /// [`function_access::OPEN`] or [`function_access::RESTRICTED`].
            pub access: u32,
            /// Bits of [`function_flag`].
            pub flags: u32,
            /// Its name.
            pub name: Str,
        }
        /// An API in the directory (`apis`).
        pub struct ApiInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// What kind of plugin offers it, one of [`plugin_kind`].
            pub kind: u32,
            /// Its major version.
            pub major: u32,
            /// Its minor version.
            pub minor: u32,
            /// Its name.
            pub name: Str,
            /// The id of the plugin that offers it.
            pub plugin: Str,
            /// Its functions.
            pub functions: Items<FunctionInfo>,
        }
    }
}

interface! {
    /// Calls between plugins of every kind.
    ///
    /// APIs are offered in `load` (or later) and called from `enable` on. When one comes or goes
    /// while the server runs, the events [`event::PLUGIN_API_ADDED`] and
    /// [`event::PLUGIN_API_REMOVED`] tell.
    ///
    /// [`event::PLUGIN_API_ADDED`]: crate::events::event::PLUGIN_API_ADDED
    /// [`event::PLUGIN_API_REMOVED`]: crate::events::event::PLUGIN_API_REMOVED
    pub interface Interop = "soulshale.interop" (1, 1), export soulshale_interop {
        /// Offers an API, in `load` or while the plugin is enabled, from any thread; writes its
        /// handle. It replaces the plugin's earlier one of the same name and major version,
        /// whose functions are then found anew.
        fn offer(plugin: PluginId, spec: In<ApiSpec>) -> u64 [host];
        /// Withdraws an API by its handle. Calls that are running finish; `call_later` calls
        /// that wait for it end with [`status::DISABLED`], those it still owes an answer with
        /// [`interop_status::UNCLEAR`]. The same happens to every API of a plugin that is
        /// disabled or reloaded.
        fn withdraw(plugin: PluginId, api: u64) [host];
        /// Finds a function of the API `api` with this major version and at least this minor
        /// one: a number for the calls, good until the API goes away and never used again after
        /// that (calls then answer [`status::NOT_FOUND`]: find it anew). [`status::NOT_FOUND`]
        /// tells what is missing in its text; [`status::DISABLED`] while the provider does not
        /// run.
        fn find(plugin: PluginId, api: Str, major: u32, minor: u32, function: Str) -> u64 [host];
        /// Calls a function on this thread and writes its answer. `ctx` is the context of the
        /// running callback (what it owns, the function may touch; the caller's lock of a
        /// `serialized` plugin stays held), or null outside every callback. Since 1.1 it does not
        /// wait for a plugin with [`call_flag::NO_WAIT`].
        fn call(plugin: PluginId, ctx: Ctx, request: In<CallRequest>) -> Bytes [host];
        /// Calls a function as a task of its provider and writes the number of the call. Nobody
        /// waits and no lock is held meanwhile. The reply runs exactly once, at the latest
        /// [`interop_limits::TIMEOUT_SECONDS`] after the call: a call the provider did not begin
        /// by then ends with [`interop_status::BUSY`] and never runs, one it began with
        /// [`interop_status::UNCLEAR`]. Only when the calling plugin goes away there is no
        /// reply. A refusal at once (any status but `OK`) means no reply either. From `enable`
        /// on, from any thread.
        fn call_later(plugin: PluginId, request: In<CallRequest>, reply: In<ReplySpec>) -> u64 [host];
        /// Answers a call the plugin's function left open ([`interop_status::PENDING`]), once,
        /// from any thread: `result` is [`status::OK`] with the answer in `data`, or an error
        /// with its text. [`status::NOT_FOUND`] when nobody waits any more: it was answered or
        /// given up, or its caller went away.
        fn answer(plugin: PluginId, call: u64, result: i32, data: Bytes) [host];
        /// The APIs plugins offer now, those of plugins that do not run left out, by name and
        /// version.
        fn apis(plugin: PluginId) -> Each<ApiInfo> [host];
    }
}

unit!(Interop);
