//! Calls of another plugin's function as a task of that plugin (`interop.call_later`).
//!
//! An open call is one entry of [`State`], owned by the host from the call to its end. Whoever
//! takes the entry out ends the call: the function's return, `interop.answer`, the time limit,
//! or the provider that goes away. So it ends exactly once, and its reply is one task of the
//! caller. The function runs only if its task finds the entry waiting: a call that was given up
//! before never runs. No lock is held while plugin code runs or is freed.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, Weak};

use soulshale_abi::interop::{
    CallReply, ReplyFn, ReplySpec, call_flag, interop_limits, interop_status,
};
use soulshale_abi::scheduler::{TaskFn, TaskSpec};
use soulshale_abi::{self as abi, Bytes, Status, Str, status};
use soulshale_platform::time::{Duration, Instant};

use super::call::{self, Answer};
use super::{Api, Target, Who, check_size};
use crate::api::{Error, Result};
use crate::lockcheck::CheckedMutex;
use crate::scheduler::Request;
use crate::user::UserData;
use crate::{Inner, Plugin};

const TIMEOUT: Duration = Duration::from_secs(interop_limits::TIMEOUT_SECONDS as u64);
/// How many ticks pass between two looks for calls that wait too long.
const LOOK_EVERY: u32 = 20;

#[derive(Default)]
pub(super) struct Later {
    /// The entries of [`State::calls`], read once per tick.
    open: AtomicUsize,
    ticks: AtomicU32,
    state: CheckedMutex<State>,
}

#[derive(Default)]
struct State {
    last: u64,
    calls: HashMap<u64, Open>,
    /// What each caller has open until its replies ran, by [`key`].
    used: HashMap<Key, Used>,
}

/// A caller: its plugin and the address of its identity, 0 without one.
type Key = (u32, usize);

#[derive(Clone, Copy, Default)]
struct Used {
    calls: usize,
    bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Its task has not begun.
    Waiting,
    /// The function runs.
    Running,
    /// The function returned and answers later.
    Owed,
}

struct Open {
    target: Target,
    caller: Who,
    /// The request, until the function gets it.
    data: Vec<u8>,
    /// The bytes it counts in [`Used`].
    bytes: usize,
    stage: Stage,
    since: Instant,
    reply: Reply,
}

/// Who gets the answer.
struct Reply {
    owner: abi::Owner,
    run: ReplyFn,
    user: UserData,
}

fn key(who: &Who) -> Key {
    let hosted = who.hosted.as_ref().map_or(0, |h| Arc::as_ptr(h).addr());
    (who.plugin.local, hosted)
}

impl State {
    /// Takes the bytes of a call off its caller's account, and the call too when `ended`.
    fn give_back(&mut self, key: Key, bytes: usize, ended: bool) {
        if let Some(used) = self.used.get_mut(&key) {
            used.bytes = used.bytes.saturating_sub(bytes);
            used.calls = used.calls.saturating_sub(usize::from(ended));
            if used.calls == 0 {
                self.used.remove(&key);
            }
        }
    }
}

impl Later {
    pub(super) fn any(&self) -> bool {
        self.open.load(Ordering::Relaxed) != 0
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let result = f(&mut state);
        self.open.store(state.calls.len(), Ordering::Relaxed);
        result
    }

    /// Takes the open call `number` out when `which` holds: the taker ends it.
    fn take(&self, number: u64, which: impl FnOnce(&Open) -> bool) -> Option<Open> {
        self.with(|state| {
            state.calls.get(&number).filter(|open| which(open))?;
            state.calls.remove(&number)
        })
    }

    /// Takes every open call out for which `which` holds.
    fn take_all(&self, mut which: impl FnMut(&Open) -> bool) -> Vec<(u64, Open)> {
        self.with(|state| state.calls.extract_if(|_, open| which(open)).collect())
    }
}

/// A one-time task at once on `owner`.
fn task(owner: abi::Owner, run: TaskFn, drop: abi::DropFn, user: *mut c_void) -> TaskSpec {
    TaskSpec {
        size: abi::size_of::<TaskSpec>(),
        owner,
        delay_ticks: 0,
        period_ticks: 0,
        run,
        drop: Some(drop),
        user,
        // The reply runs also when its entity is gone.
        retired: Some(run),
        flags: 0,
    }
}

fn owner(kind: u32) -> abi::Owner {
    abi::Owner {
        kind,
        world: abi::WorldHandle::NONE,
        pos: abi::BlockPos { x: 0, y: 0, z: 0 },
        entity: abi::Uuid::NIL,
    }
}

/// Schedules `data` as a task of `plugin`; given back when the scheduler refuses it.
fn schedule<T>(
    inner: &Inner,
    plugin: &Plugin,
    owner: abi::Owner,
    (run, drop): (TaskFn, abi::DropFn),
    data: Box<T>,
) -> std::result::Result<(), (Error, Box<T>)> {
    let user = Box::into_raw(data);
    let spec = task(owner, run, drop, user.cast());
    let scheduled = Request::new(inner, &spec, 0).and_then(|request| {
        let id = inner.tasks.schedule(inner, plugin, &request);
        id.map_err(Error::from)
    });
    match scheduled {
        Ok(_) => Ok(()),
        // SAFETY: the scheduler refused the task, so it does not keep the box made above.
        Err(e) => Err((e, unsafe { Box::from_raw(user) })),
    }
}

/// Runs `f`, the host's part of a task, without letting a panic of it into the scheduler.
fn contained(f: impl FnOnce() -> Status) -> Status {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        log::error!("A call between plugins failed inside the server");
        status::ERROR
    })
}

/// The task of the provider that runs an open call.
struct FunctionTask {
    inner: Weak<Inner>,
    number: u64,
}

impl Inner {
    /// `interop.call_later`.
    pub(crate) fn call_api_later(
        &self,
        caller: Who,
        function: u64,
        data: &[u8],
        reply: &ReplySpec,
    ) -> Result<u64> {
        if (reply.size as usize) < size_of::<ReplySpec>() {
            return Err(Error::invalid("the reply record is too small"));
        }
        let target = self.callable(&caller, function, data)?;
        if !caller.runs() {
            return Err(Error::new(
                status::DISABLED,
                "a plugin that does not run gets no reply",
            ));
        }
        // An owner that is unknown or not loaded is refused now, not when the answer is there.
        Request::new(
            self,
            &task(reply.owner, run_reply, drop_reply, std::ptr::null_mut()),
            0,
        )?;
        let inner = self.self_arc().ok_or_else(Error::wrong_phase)?;
        let user = UserData::new(
            &caller.plugin,
            reply.user,
            reply.drop,
            "dropping a reply's data",
        );
        let open = Open {
            bytes: data.len(),
            data: data.to_vec(),
            stage: Stage::Waiting,
            since: soulshale_platform::time::now(),
            reply: Reply {
                owner: reply.owner,
                run: reply.run,
                user,
            },
            target: target.clone(),
            caller,
        };
        let (account, bytes) = (key(&open.caller), open.bytes);
        let mut open = Some(open);
        let added = self.interop.later.with(|state| {
            let used = state.used.entry(account).or_default();
            if used.calls >= interop_limits::MAX_PENDING as usize
                || used.bytes + bytes > interop_limits::MAX_PENDING_BYTES as usize
            {
                return None;
            }
            used.calls += 1;
            used.bytes += bytes;
            state.last += 1;
            state.calls.insert(state.last, open.take()?);
            Some(state.last)
        });
        let Some(number) = added else {
            if let Some(open) = open {
                open.reply.user.refuse();
            }
            return Err(Error::new(
                status::LIMIT,
                "too many calls are open: at most 1024 with 16 MiB per plugin",
            ));
        };
        let provider = &target.api.provider.plugin;
        let run: (TaskFn, abi::DropFn) = (run_function, drop_function);
        let data = Box::new(FunctionTask {
            inner: Arc::downgrade(&inner),
            number,
        });
        if let Err((e, _)) = schedule(self, provider, owner(target.api.later), run, data)
            && let Some(open) = self.interop.later.take(number, |_| true)
        {
            self.interop
                .later
                .with(|state| state.give_back(key(&open.caller), open.bytes, true));
            open.reply.user.refuse();
            return Err(e);
        }
        Ok(number)
    }

    /// `interop.answer`.
    pub(crate) fn answer_api(
        &self,
        plugin: &Plugin,
        number: u64,
        result: Status,
        data: &[u8],
    ) -> Result<()> {
        check_size(data.len())?;
        if result == interop_status::PENDING {
            return Err(Error::invalid("an answer is a result or an error"));
        }
        let open = self
            .interop
            .later
            .take(number, |open| {
                open.target.api.provider.plugin.local == plugin.local
                    && open.stage != Stage::Waiting
            })
            .ok_or_else(|| Error::not_found("nobody waits for this answer any more"))?;
        let answer = Answer::of(data).end(&open.target, result);
        self.reply(number, open, answer);
        Ok(())
    }

    /// Hands the end of a call that was taken out to its caller.
    fn reply(&self, number: u64, open: Open, answer: Result<Vec<u8>>) {
        let account = key(&open.caller);
        let size = answer.as_ref().map_or(0, Vec::len);
        // The request is done; its answer counts until the reply ran.
        let fits = self.interop.later.with(|state| {
            state.give_back(account, open.bytes, false);
            let used = state.used.entry(account).or_default();
            let fits = used.bytes + size <= interop_limits::MAX_PENDING_BYTES as usize;
            used.bytes += if fits { size } else { 0 };
            fits
        });
        let answer = if fits {
            answer
        } else {
            Err(Error::new(
                interop_status::UNCLEAR,
                "the call ended, but its answer is lost: the answers waiting for this plugin \
                 have more than 16 MiB",
            ))
        };
        let (result, data, error) = match answer {
            Ok(data) => (status::OK, data, String::new()),
            Err(e) => (e.code, Vec::new(), e.message().to_owned()),
        };
        let mut to = open.reply.owner;
        let mut reply = Box::new(ReplyTask {
            inner: self
                .self_arc()
                .map_or_else(Weak::new, |i| Arc::downgrade(&i)),
            caller: open.caller,
            number,
            result,
            data,
            error,
            run: open.reply.run,
            user: open.reply.user,
        });
        let plugin = Arc::clone(&reply.caller.plugin);
        loop {
            if !reply.caller.runs() {
                return;
            }
            let run: (TaskFn, abi::DropFn) = (run_reply, drop_reply);
            match schedule(self, &plugin, to, run, reply) {
                Ok(()) => return,
                // Its world is gone.
                Err((_, back)) if to.kind != abi::owner::GLOBAL => {
                    reply = back;
                    to = owner(abi::owner::GLOBAL);
                }
                Err(_) => return,
            }
        }
    }

    /// Runs the open call `number` as a task of its provider, in the context `ctx`.
    fn run_later(&self, number: u64, ctx: abi::Ctx) {
        let begun = self.interop.later.with(|state| {
            let open = state.calls.get_mut(&number)?;
            open.stage = Stage::Running;
            let data = std::mem::take(&mut open.data);
            Some((open.target.clone(), open.caller.clone(), data))
        });
        // Given up, or its caller is gone.
        let Some((target, caller, data)) = begun else {
            return;
        };
        let provider = &target.api.provider;
        let mut answer = Answer::default();
        let answer = if !provider.runs() {
            Err(super::stopped(&target.api))
        } else if let Err(refused) = self.interop.check_access(&caller, &target) {
            // The rights may have changed since the call was made.
            Err(refused)
        } else {
            let flags = (call_flag::LATER, number);
            let result = call::run(&target, &caller, flags, &data, ctx, &mut answer);
            if result == status::PANICKED {
                provider.plugin.function_panicked();
            }
            if result == interop_status::PENDING {
                self.owe(number, &target.api);
                return;
            }
            answer.end(&target, result)
        };
        if let Some(open) = self.interop.later.take(number, |_| true) {
            self.reply(number, open, answer);
        }
    }

    /// The function returned without an answer. A provider that was stopped meanwhile gives none
    /// any more ([`providers_gone`] looked before the call was owed).
    fn owe(&self, number: u64, api: &Api) {
        self.interop.later.with(|state| {
            if let Some(open) = state.calls.get_mut(&number) {
                open.stage = Stage::Owed;
            }
        });
        if !api.provider.runs()
            && let Some(open) = self.interop.later.take(number, |_| true)
        {
            let answer = Err(unanswered(&open.target));
            self.reply(number, open, answer);
        }
    }
}

/// The provider went away with the call.
fn unanswered(target: &Target) -> Error {
    Error::new(
        interop_status::UNCLEAR,
        format!(
            "{} stopped before it answered {}; what it was asked to do may have happened",
            target.api.provider.id(),
            target.name()
        ),
    )
}

/// Ends the calls that wait for `apis`, which left the directory. A function that runs ends by
/// itself.
pub(super) fn providers_gone(inner: &Inner, apis: &[Arc<Api>]) {
    let ended = inner.interop.later.take_all(|open| {
        open.stage != Stage::Running && apis.iter().any(|api| Arc::ptr_eq(api, &open.target.api))
    });
    for (number, open) in ended {
        let answer = Err(if open.stage == Stage::Waiting {
            super::stopped(&open.target.api)
        } else {
            unanswered(&open.target)
        });
        inner.reply(number, open, answer);
    }
}

/// Drops the calls of callers that went away, without a reply.
pub(super) fn callers_gone(inner: &Inner, gone: impl Fn(&Who) -> bool) {
    let later = &inner.interop.later;
    let dropped = later.take_all(|open| gone(&open.caller));
    if dropped.is_empty() {
        return;
    }
    later.with(|state| {
        for (_, open) in &dropped {
            state.give_back(key(&open.caller), open.bytes, true);
        }
    });
}

/// Gives up the calls that are open too long at `now`, and those a provider that stopped by
/// itself (a crash) owes an answer. Looks every [`LOOK_EVERY`] ticks.
pub(super) fn expire(inner: &Inner, now: Instant) {
    let later = &inner.interop.later;
    if later
        .ticks
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(LOOK_EVERY)
    {
        expire_now(inner, now);
    }
}

pub(super) fn expire_now(inner: &Inner, now: Instant) {
    let ended = inner.interop.later.take_all(|open| {
        now.saturating_duration_since(open.since) >= TIMEOUT
            || (open.stage == Stage::Owed && !open.target.api.provider.runs())
    });
    for (number, open) in ended {
        let (target, provider) = (&open.target, open.target.api.provider.id());
        let seconds = interop_limits::TIMEOUT_SECONDS;
        let answer = Err(if open.stage == Stage::Waiting {
            Error::new(
                interop_status::BUSY,
                format!(
                    "{provider} did not begin {} within {seconds} seconds; it will not run",
                    target.name()
                ),
            )
        } else if open.stage == Stage::Owed && !target.api.provider.runs() {
            unanswered(target)
        } else {
            Error::new(
                interop_status::UNCLEAR,
                format!(
                    "{provider} did not answer {} within {seconds} seconds; what it was asked \
                     to do may have happened",
                    target.name()
                ),
            )
        });
        inner.reply(number, open, answer);
    }
}

unsafe extern "C" fn run_function(user: *mut c_void, ctx: abi::Ctx) -> Status {
    // SAFETY: the scheduler passes the box of `call_api_later`, which it keeps until the drop.
    let task = unsafe { &*user.cast::<FunctionTask>() };
    contained(|| {
        if let Some(inner) = task.inner.upgrade() {
            inner.run_later(task.number, ctx);
        }
        status::OK
    })
}

/// Frees the task of a provider. One that never ran leaves its call waiting: the provider was
/// stopped or its tasks dropped.
unsafe extern "C" fn drop_function(user: *mut c_void) {
    // SAFETY: the scheduler hands the box of `call_api_later` back once.
    let task = unsafe { Box::from_raw(user.cast::<FunctionTask>()) };
    contained(|| {
        if let Some(inner) = task.inner.upgrade() {
            let waits = |open: &Open| open.stage == Stage::Waiting;
            if let Some(open) = inner.interop.later.take(task.number, waits) {
                let answer = Err(super::stopped(&open.target.api));
                inner.reply(task.number, open, answer);
            }
        }
        status::OK
    });
}

/// The task of the caller that takes the answer.
struct ReplyTask {
    inner: Weak<Inner>,
    caller: Who,
    number: u64,
    result: Status,
    data: Vec<u8>,
    error: String,
    run: ReplyFn,
    user: UserData,
}

impl Drop for ReplyTask {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            let account = key(&self.caller);
            inner
                .interop
                .later
                .with(|state| state.give_back(account, self.data.len(), true));
        }
    }
}

unsafe extern "C" fn run_reply(user: *mut c_void, ctx: abi::Ctx) -> Status {
    // SAFETY: the scheduler passes the box of `Inner::reply`, which it keeps until the drop.
    let task = unsafe { &*user.cast::<ReplyTask>() };
    // A hosted plugin was disabled meanwhile, its host runs on.
    if !task.caller.runs() {
        return status::OK;
    }
    let reply = CallReply {
        size: abi::size_of::<CallReply>(),
        status: task.result,
        call: task.number,
        data: Bytes::new(&task.data),
        error: Str::new(&task.error),
    };
    // SAFETY: the caller's function with its data; the record and the context live for the call.
    unsafe { (task.run)(task.user.ptr(), ctx, &raw const reply) }
}

unsafe extern "C" fn drop_reply(user: *mut c_void) {
    // SAFETY: the scheduler hands the box of `Inner::reply` back once.
    let task = unsafe { Box::from_raw(user.cast::<ReplyTask>()) };
    contained(|| {
        drop(task);
        status::OK
    });
}
