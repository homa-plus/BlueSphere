//! Offering functions to other plugins: [`Load::offer`].

use std::ffi::c_void;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_abi::interop::{
    ApiSpec, FunctionCall, FunctionSpec, call_flag, function_access, function_flag, interop_status,
};
use soulshale_abi::{self as abi, ByteSink, Bytes, Status, Str, owner, status};

use super::PluginKind;
use super::data::{Data, FromData};
use crate::ctx::{Ctx, Owner};
use crate::entry::{Concurrent, Handover, Mode, Serialized, drop_box, guard};
use crate::error::{Error, ErrorCode, Result};
use crate::load::Load;
use crate::raw;
use crate::text::str as text;

/// A call another plugin makes, as the function gets it.
#[derive(Debug)]
pub struct Call<'a> {
    caller: &'a str,
    kind: PluginKind,
    no_wait: bool,
    data: Data,
}

impl Call<'_> {
    /// A field of the request: `call.get::<String>("item")?` ([`Data::get`]). Read all of them
    /// before you change anything.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] when the field is missing or has another type.
    pub fn get<T: FromData>(&self, field: &str) -> Result<T> {
        self.data.get(field)
    }

    /// The request.
    pub fn data(&self) -> &Data {
        &self.data
    }

    /// The id of the plugin that calls. The server says it, so no plugin can pretend to be another
    /// one.
    pub fn caller(&self) -> &str {
        self.caller
    }

    /// What kind of plugin calls.
    pub fn caller_kind(&self) -> PluginKind {
        self.kind
    }

    /// Whether another thread may be waiting for this call ([`PluginApi::try_call_from_thread`], a
    /// Paper plugin off the main thread): then do not wait for a task, a world or another thread,
    /// which could hang the server. Return an error instead. Calls of other plugins end with
    /// [`ErrorCode::Busy`] by themselves.
    ///
    /// [`PluginApi::try_call_from_thread`]: super::PluginApi::try_call_from_thread
    pub fn must_not_wait(&self) -> bool {
        self.no_wait
    }
}

type RunNow<P, M> = Box<
    dyn Fn(<M as Mode<P>>::This<'_>, &Ctx<'_>, &Call<'_>) -> Result<Data> + Send + Sync + 'static,
>;
type RunLater<P, M> = Box<
    dyn Fn(<M as Mode<P>>::This<'_>, &Ctx<'_>, &Call<'_>, Answer) -> Result<()>
        + Send
        + Sync
        + 'static,
>;

enum Run<P: 'static, M: Mode<P>> {
    Now(RunNow<P, M>),
    Later(RunLater<P, M>),
}

struct Function<P: 'static, M: Mode<P>> {
    name: String,
    access: u32,
    flags: u32,
    run: Run<P, M>,
}

/// Functions a plugin is about to offer ([`Load::offer`]). A function is added with
/// [`open`](ApiOffer::open) or [`restricted`](ApiOffer::restricted), so whoever writes it decides
/// who may call it; [the module](super#open-or-restricted) says what belongs where.
#[must_use = "functions are offered only once `register` is called"]
pub struct ApiOffer<'l, P: 'static, M: Mode<P> = Serialized> {
    name: String,
    version: (u32, u32),
    later: Owner,
    functions: Vec<Function<P, M>>,
    _load: PhantomData<&'l mut Load<P, M>>,
}

impl<P: 'static, M: Mode<P>> std::fmt::Debug for ApiOffer<'_, P, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiOffer")
            .field("name", &self.name)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl<P: Send + 'static, M: Mode<P>> Load<P, M> {
    /// Offers functions to other plugins: `load.offer("shop", (1, 0)).open(..).register()?`. `name`
    /// is this plugin's id, alone or with `:` and a name of yours (`shop:orders`). `version` is the
    /// major and the minor version: raise the minor one when you add functions or fields, the major
    /// one when callers have to change something.
    pub fn offer(&mut self, name: &str, version: (u32, u32)) -> ApiOffer<'_, P, M> {
        ApiOffer {
            name: name.to_owned(),
            version,
            later: Owner::Global,
            functions: Vec::new(),
            _load: PhantomData,
        }
    }
}

impl<P: Send + 'static, M: Mode<P>> ApiOffer<'_, P, M> {
    /// Adds a function **every plugin may call**, also one in a sandbox (WebAssembly). Only for what
    /// gives a caller no power: it reads what everyone may know (a price), or does what the caller
    /// could do itself.
    pub fn open<F>(self, function: &str, run: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &Call<'_>) -> Result<Data> + Send + Sync + 'static,
    {
        self.add(function, function_access::OPEN, Run::Now(Box::new(run)))
    }

    /// Adds a function that a plugin in a sandbox (WebAssembly) may call **only after the server's
    /// owner allowed it** (`/wasm grant <plugin> plugins.call.<your id>`). For everything that
    /// changes something or tells what not everyone may know: giving money, setting a price.
    /// Native and Paper plugins have no sandbox and can always call it.
    pub fn restricted<F>(self, function: &str, run: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &Call<'_>) -> Result<Data> + Send + Sync + 'static,
    {
        self.add(
            function,
            function_access::RESTRICTED,
            Run::Now(Box::new(run)),
        )
    }

    /// [`ApiOffer::open`] for a function that answers later, with its [`Answer`]: it may ask a
    /// database first. Others call it with [`PluginApi::call_later`](super::PluginApi::call_later);
    /// a call that waits for the answer gets [`ErrorCode::Busy`].
    pub fn open_later<F>(self, function: &str, run: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &Call<'_>, Answer) -> Result<()> + Send + Sync + 'static,
    {
        self.add(function, function_access::OPEN, Run::Later(Box::new(run)))
    }

    /// [`ApiOffer::restricted`] for a function that answers later, as [`ApiOffer::open_later`].
    pub fn restricted_later<F>(self, function: &str, run: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &Call<'_>, Answer) -> Result<()> + Send + Sync + 'static,
    {
        self.add(
            function,
            function_access::RESTRICTED,
            Run::Later(Box::new(run)),
        )
    }

    /// Where the functions run for a call with a later answer: [`Owner::Global`] (the default),
    /// [`Owner::Exclusive`] or [`Owner::Background`].
    pub fn later_on(mut self, owner: Owner) -> Self {
        self.later = owner;
        self
    }

    fn add(mut self, function: &str, access: u32, run: Run<P, M>) -> Self {
        self.functions.push(Function {
            name: function.to_owned(),
            access,
            flags: 0,
            run,
        });
        self
    }

    /// Offers the functions. They replace those this plugin offered under the same name and major
    /// version.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] for a name that does not begin with the plugin's id, a name
    /// that comes twice or another owner than [`ApiOffer::later_on`] names;
    /// [`ErrorCode::Unsupported`] on a server without `soulshale.interop`.
    pub fn register(self) -> Result<ApiHandle> {
        let later = self.later.to_raw().kind;
        if ![owner::GLOBAL, owner::EXCLUSIVE, owner::BACKGROUND].contains(&later) {
            return Err(Error::new(
                ErrorCode::InvalidArgument,
                "functions answer later on the global, the exclusive or a background owner",
            ));
        }
        let (specs, runs): (Vec<_>, Vec<Run<P, M>>) = self
            .functions
            .into_iter()
            .map(|f| ((f.name, f.access, f.flags), f.run))
            .unzip();
        let functions: Vec<FunctionSpec> = specs
            .iter()
            .map(|(name, access, flags)| FunctionSpec {
                size: abi::size_of::<FunctionSpec>(),
                access: *access,
                flags: *flags,
                name: Str::new(name),
            })
            .collect();
        let user = Handover::new(runs);
        let spec = ApiSpec {
            size: abi::size_of::<ApiSpec>(),
            identity: 0,
            name: Str::new(&self.name),
            major: self.version.0,
            minor: self.version.1,
            later,
            functions: abi::Items::new(&functions),
            run: run::<P, M>,
            drop: Some(drop_box::<Vec<Run<P, M>>>),
            user: user.user(),
        };
        // SAFETY: the functions match `user`, which stays valid until the host drops it; the names
        // outlive the call.
        user.settle(unsafe { raw::interop::offer(&spec) })
            .map(ApiHandle)
    }
}

impl<P: Send + Sync + 'static> ApiOffer<'_, P, Concurrent> {
    /// Lets the function added last run while this plugin is already in a call on the same thread
    /// (it called a plugin that calls it back). Without it such a call gets [`ErrorCode::Busy`].
    pub fn nested(self) -> Self {
        self.flag(function_flag::NESTED)
    }

    /// Lets the function added last also run while a world is generated, on several threads at
    /// once. Without it a call from there gets [`ErrorCode::Busy`].
    pub fn in_world_generation(self) -> Self {
        self.flag(function_flag::CONCURRENT)
    }

    fn flag(mut self, flag: u32) -> Self {
        if let Some(f) = self.functions.last_mut() {
            f.flags |= flag;
        }
        self
    }
}

/// Offered functions, to withdraw them. They also go away when the plugin is turned off or
/// reloaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApiHandle(u64);

impl ApiHandle {
    /// Withdraws the functions; calls that run finish.
    ///
    /// # Errors
    /// [`ErrorCode::NotFound`] when they are gone already.
    pub fn withdraw(self) -> Result<()> {
        raw::interop::withdraw(self.0)
    }
}

/// Where the answer of a call stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The function runs.
    Inside,
    /// The function runs and let go of the [`Answer`] without using it.
    Lost,
    /// The function returned, the answer is still to come.
    Open,
    /// The call is answered.
    Done,
}

struct Open {
    call: u64,
    stage: Mutex<Stage>,
}

impl Open {
    /// Moves on to what `next` makes of the stage; the stage before.
    fn step(&self, next: impl FnOnce(Stage) -> Stage) -> Stage {
        let mut stage = self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        let before = *stage;
        *stage = next(before);
        before
    }
}

const LOST: &str =
    "the function ended without an answer; what it was asked to do may have happened";

/// The answer a function still owes ([`ApiOffer::open_later`]). Keep it, hand it to a task or a
/// thread, and [`send`](Answer::send) the answer within 30 seconds. When it is dropped without an
/// answer the caller gets [`ErrorCode::Unclear`].
#[must_use = "the caller waits until the answer is sent"]
pub struct Answer(Arc<Open>);

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Answer").field(&self.0.call).finish()
    }
}

impl Answer {
    /// Answers the call, from any thread. An `Err` reaches the caller as [`ErrorCode::Other`] with
    /// its text.
    ///
    /// # Errors
    /// [`ErrorCode::NotFound`] when nobody waits any more: the time is over or the caller is gone.
    pub fn send(self, answer: Result<Data>) -> Result<()> {
        if self.0.step(|_| Stage::Done) == Stage::Done {
            return Err(Error::new(
                ErrorCode::NotFound,
                "the call is answered already",
            ));
        }
        let (code, bytes) = wire(answer);
        raw::interop::answer(self.0.call, code, &bytes)
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        let before = self.0.step(|stage| match stage {
            Stage::Inside => Stage::Lost,
            _ => Stage::Done,
        });
        if before == Stage::Open {
            let _ = raw::interop::answer(self.0.call, interop_status::UNCLEAR, LOST.as_bytes());
        }
    }
}

/// The result of a function that ran, as the host takes it. An error of it never tells the caller
/// that nothing happened: the codes that say so (`NOT_FOUND`, `BUSY`) may come from anything the
/// function did, after it did something else.
fn wire(answer: Result<Data>) -> (Status, Vec<u8>) {
    match answer.and_then(|data| data.encode()) {
        Ok(bytes) => (status::OK, bytes),
        Err(e) => {
            let code = match e.code() {
                ErrorCode::Unclear => interop_status::UNCLEAR,
                _ => status::ERROR,
            };
            let text = e.message().map_or_else(|| e.to_string(), ToOwned::to_owned);
            (code, text.into_bytes())
        }
    }
}

/// Runs a function another plugin calls.
unsafe extern "C" fn run<P: Send + 'static, M: Mode<P>>(
    user: *mut c_void,
    ctx: abi::Ctx,
    call: *const FunctionCall,
    answer: *const ByteSink,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the box of `register`, alive until the host drops it; the record and
        // the sink are valid for the call.
        let (runs, record, sink) = unsafe {
            (
                user.cast::<Vec<Run<P, M>>>().as_ref(),
                call.as_ref(),
                answer.as_ref(),
            )
        };
        let (Some(runs), Some(record), Some(sink)) = (runs, record, sink) else {
            return status::INVALID_ARGUMENT;
        };
        let write = |code: Status, bytes: &[u8]| {
            // SAFETY: the sink takes its own state and bytes valid for the call.
            unsafe { (sink.write)(sink.state, Bytes::new(bytes)) };
            code
        };
        let Some(run) = runs.get(record.function as usize) else {
            return write(status::NOT_FOUND, b"there is no such function");
        };
        // SAFETY: the record's bytes and strings are valid for the call.
        let (data, caller) = unsafe { (record.data.as_slice(), text(record.caller)) };
        let data = match Data::decode(data) {
            Ok(data) => data,
            Err(e) => {
                let why = e.message().unwrap_or_default();
                return write(status::INVALID_ARGUMENT, why.as_bytes());
            }
        };
        let call = Call {
            caller,
            kind: PluginKind::from_raw(record.caller_kind),
            no_wait: record.flags & call_flag::NO_WAIT != 0,
            data,
        };
        let ctx = Ctx::new(ctx);
        // The state of the plugin is in use by a call this one is nested in: nothing ran.
        let busy = || write(interop_status::BUSY, b"the plugin is in a call of its own");
        match run {
            Run::Now(f) => match M::with(|this| f(this, &ctx, &call)) {
                Some(answer) => {
                    let (code, bytes) = wire(answer);
                    write(code, &bytes)
                }
                None => busy(),
            },
            Run::Later(_) if record.flags & call_flag::LATER == 0 => write(
                interop_status::BUSY,
                b"this function answers later: call it with call_later",
            ),
            Run::Later(f) => {
                let open = Arc::new(Open {
                    call: record.call,
                    stage: Mutex::new(Stage::Inside),
                });
                let answer = Answer(Arc::clone(&open));
                match M::with(|this| f(this, &ctx, &call, answer)) {
                    None => busy(),
                    Some(Err(e)) if open.step(|_| Stage::Done) != Stage::Done => {
                        let (code, bytes) = wire(Err(e));
                        write(code, &bytes)
                    }
                    Some(_) => match open.step(|stage| match stage {
                        Stage::Inside => Stage::Open,
                        _ => Stage::Done,
                    }) {
                        Stage::Lost => write(interop_status::UNCLEAR, LOST.as_bytes()),
                        _ => interop_status::PENDING,
                    },
                }
            }
        }
    })
}
