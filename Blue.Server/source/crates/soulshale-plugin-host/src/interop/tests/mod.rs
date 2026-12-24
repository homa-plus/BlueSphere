//! Calls between plugins: what they need to be tried in a host without a game.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

mod access;
mod cycles;
mod directory;
mod events;
mod later;

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_abi::interop::{
    ApiSpec, CallRequest, FunctionCall, FunctionSpec, function_access, function_flag,
};
use soulshale_abi::{self as abi, Bytes, Items, Status, Str, owner, size_of, status};

use crate::api::HostCall;
use crate::api::interop::InteropHost as _;
use crate::api::route::tests::plugin_named;
use crate::lockcheck::CheckedMutex;
use crate::serial_lock::SerialLock;
use crate::{NoWorlds, Plugin, PluginHost, RUNNING};

pub(crate) const NESTED: u32 = function_flag::NESTED;

/// A call as a function of the tests gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    caller: String,
    kind: u32,
    function: u32,
    flags: u32,
    call: u64,
    data: Vec<u8>,
}

/// What an API of the tests does.
pub(crate) type Body = dyn Fn(abi::Ctx, &Seen) -> (Status, Vec<u8>) + Send + Sync;

unsafe extern "C" fn run(
    user: *mut c_void,
    ctx: abi::Ctx,
    call: *const FunctionCall,
    answer: *const abi::ByteSink,
) -> Status {
    // SAFETY: the box of `offer`, and the record, its data and the sink of the running call.
    let (body, seen, sink) = unsafe {
        let call = &*call;
        let seen = Seen {
            caller: call.caller.to_str().expect("UTF-8").to_owned(),
            kind: call.caller_kind,
            function: call.function,
            flags: call.flags,
            call: call.call,
            data: call.data.as_slice().to_vec(),
        };
        (&*user.cast::<Box<Body>>(), seen, &*answer)
    };
    let (result, data) = body(ctx, &seen);
    // SAFETY: the sink is valid for the call.
    unsafe { (sink.write)(sink.state, Bytes::new(&data)) };
    result
}

unsafe extern "C" fn free(user: *mut c_void) {
    // SAFETY: the box of `offer`, handed back once.
    drop(unsafe { Box::from_raw(user.cast::<Box<Body>>()) });
}

/// A running host.
pub(crate) fn running() -> PluginHost {
    let host = PluginHost::empty();
    host.inner.phase.store(RUNNING, Ordering::Release);
    host
}

pub(crate) fn serialized(host: &PluginHost, id: &'static str) -> Arc<Plugin> {
    plugin_named(host, id, Some(SerialLock::default()))
}

pub(crate) fn on<'a>(host: &'a PluginHost, plugin: &'a Arc<Plugin>) -> HostCall<'a> {
    HostCall {
        inner: &host.inner,
        plugin,
    }
}

fn open(name: &'static str) -> FunctionSpec {
    function(name, function_access::OPEN, 0)
}

fn function(name: &'static str, access: u32, flags: u32) -> FunctionSpec {
    FunctionSpec {
        size: size_of::<FunctionSpec>(),
        access,
        flags,
        name: Str::new(name),
    }
}

/// Offers `name` 1.0 of `plugin` (or of the plugin it hosts as `identity`).
fn offer_as(
    host: &PluginHost,
    (plugin, identity): (&Arc<Plugin>, u32),
    name: &str,
    functions: &[FunctionSpec],
    body: impl Fn(abi::Ctx, &Seen) -> (Status, Vec<u8>) + Send + Sync + 'static,
) -> Result<u64, Status> {
    let body: Box<Body> = Box::new(body);
    let user = Box::into_raw(Box::new(body)).cast::<c_void>();
    let spec = ApiSpec {
        size: size_of::<ApiSpec>(),
        identity,
        name: Str::new(name),
        major: 1,
        minor: 0,
        later: owner::GLOBAL,
        functions: Items::new(functions),
        run,
        drop: Some(free),
        user,
    };
    on(host, plugin).offer(&spec).map_err(|e| {
        // SAFETY: a refused spec leaves its data to the caller.
        unsafe { free(user) };
        e.code
    })
}

fn offer(
    host: &PluginHost,
    plugin: &Arc<Plugin>,
    functions: &[FunctionSpec],
    body: impl Fn(abi::Ctx, &Seen) -> (Status, Vec<u8>) + Send + Sync + 'static,
) -> u64 {
    let name = plugin.id().to_owned();
    offer_as(host, (plugin, 0), &name, functions, body).expect("the API is offered")
}

/// Offers the one open function `run` with `flags` and gives its number.
pub(crate) fn offer_run(
    host: &PluginHost,
    plugin: &Arc<Plugin>,
    flags: u32,
    body: impl Fn(abi::Ctx, &Seen) -> (Status, Vec<u8>) + Send + Sync + 'static,
) -> u64 {
    offer(
        host,
        plugin,
        &[function("run", function_access::OPEN, flags)],
        body,
    );
    find(host, plugin.id(), "run").expect("the function is there")
}

fn find(host: &PluginHost, api: &str, function: &str) -> Result<u64, Status> {
    let found = host.inner.interop.find(api, 1, 0, function);
    found.map_err(|e| e.code)
}

/// What a call answers: its bytes, or its status and text.
type Answered = Result<Vec<u8>, (Status, String)>;

fn call_as(
    host: &PluginHost,
    (plugin, identity): (&Arc<Plugin>, u32),
    ctx: abi::Ctx,
    function: u64,
    data: &[u8],
) -> Answered {
    call_with(host, (plugin, identity), ctx, (function, 0), data)
}

fn call_with(
    host: &PluginHost,
    (plugin, identity): (&Arc<Plugin>, u32),
    ctx: abi::Ctx,
    (function, flags): (u64, u32),
    data: &[u8],
) -> Answered {
    let request = CallRequest {
        size: size_of::<CallRequest>(),
        identity,
        function,
        data: Bytes::new(data),
        flags,
    };
    on(host, plugin)
        .call(ctx, &request)
        .map_err(|e| (e.code, e.message().to_owned()))
}

/// The answer, or the status of the failure.
pub(crate) fn call(
    host: &PluginHost,
    plugin: &Arc<Plugin>,
    ctx: abi::Ctx,
    function: u64,
) -> Result<Vec<u8>, Status> {
    call_as(host, (plugin, 0), ctx, function, b"").map_err(|(code, _)| code)
}

const NO_CTX: abi::Ctx = std::ptr::null_mut();

fn ok(data: &[u8]) -> (Status, Vec<u8>) {
    (status::OK, data.to_vec())
}

/// The host and a plugin of a function's body, which must not keep the host alive.
fn weak(host: &PluginHost, plugin: &Arc<Plugin>) -> impl Fn() -> (PluginHost, Arc<Plugin>) + use<> {
    let (inner, plugin) = (Arc::downgrade(&host.inner), Arc::downgrade(plugin));
    move || {
        let inner = inner.upgrade().expect("the host lives");
        (PluginHost { inner }, plugin.upgrade().expect("the plugin"))
    }
}

/// Runs the tasks of the global owner for some ticks from `from` on.
fn ticks(host: &PluginHost, from: u64) {
    for tick in from..from + 4 {
        host.run_global_tasks(tick, &mut NoWorlds);
    }
}

type Shared<T> = Arc<CheckedMutex<Vec<T>>>;

fn taken<T>(list: &Shared<T>) -> Vec<T> {
    std::mem::take(&mut *list.lock().expect("the list"))
}
