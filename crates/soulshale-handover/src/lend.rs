//! Lending a world's `&mut` to another thread: the slot and its requests, the holds a thread
//! lends from, and the leases of callers. The one module of the crate with `unsafe`.
//!
//! # Soundness
//!
//! A lend is a scoped borrow handed to another thread for a while.
//!
//! 1. **The lender keeps the borrow alive and does not use it.** A world is lent only from a
//!    [`Frame`]: [`Slot::hold`] (and [`Slot::serve`], which is a hold) moves the caller's
//!    `&mut` world into a local of its own stack frame and records the local's address. The
//!    closure the hold runs cannot reach the world (it is mutably borrowed by the call), so
//!    from then on the world is used only through that address. The frame is registered in
//!    this thread's stack of holds ([`HOLDS`]) and unregistered before it ends, also on
//!    unwind. Only its own thread reads that stack.
//! 2. **One user at a time.** A frame lends only while it is not `busy` and sets `busy` for
//!    the lend, and for a call of its own thread on it ([`Slot::call`] on a held world). A lend
//!    publishes the address in the request, then the lease as an offer (IDLE, epoch 0) and the
//!    phase LENT (Release), and the lender does not return from [`lend_to`] (so the frame stays
//!    alive and unused) until the lease is DONE or REVOKED. The caller dereferences the address
//!    only while the lease is `IN_CALL`, which it enters by a CAS IDLE → `IN_CALL` (Acquire, after
//!    its Acquire load of LENT) and leaves by a Release store of IDLE or DONE. The lender ends a
//!    lend only by a CAS IDLE → REVOKED or by seeing DONE (both Acquire), so the two never
//!    overlap and every write of one happens before the other's next access. A wait or a call
//!    nested in the lend's own wait may end the lend in the same way ([`end_lends`],
//!    [`take_back`]) and use the frame, which is free again before the lend's wait goes on and
//!    sees that.
//!
//! 3. **No borrow escapes.** The caller's call gets `&'x mut L::World<'x>` for a lifetime
//!    `'x` the call is generic over (`for<'x>`), so it can neither keep the reference nor
//!    store a borrow of its own into the world; the world's real lifetime outlives the lend.
//!    The address is cast back to `&mut L::World` only by the [`Slot`] of the same `Core`, so
//!    with the same `L`.
//! 4. **Panics.** A call that panics leaves `IN_CALL` through a guard before unwinding further,
//!    so the lender gets its world back as after a return.
//!
//! # Liveness
//!
//! A thread that waits for a world lends what it holds meanwhile, so two threads can lend to
//! each other at once, each then waiting for its world to come back and unable to take the
//! world offered to it. An offer nobody took yet is therefore withdrawn when its caller is
//! itself lending and the lender's doorbell has the higher rank; the caller then posts its
//! request again. In every cycle of such lends the thread with the highest rank withdraws
//! and the one that lends to it keeps its offer, so that thread takes it and the cycle ends.
//! If a call uses the caller's world already, that call may need the offered one, and the caller
//! cannot withdraw anything: then the offer is withdrawn whatever the ranks are.
//! A thread that starts lending rings the lender of the world it waits for, so that lender
//! sees it at once. An offer is never withdrawn on time alone: a caller is woken by the offer
//! and may take its time to run.
//!
//! A thread that runs a call handed to it (below) inside a wait for a world cannot take that
//! world before the call ends, and the call may need the same world. So the request of such a
//! wait is covered meanwhile ([`Covered`]): nobody lends to it, and an offer it got just
//! before is withdrawn at once.
//!
//! # Help
//!
//! A world's owner B that waits for a plugin's lock held by thread A, while A waits for B
//! (directly or through others' waits) and B cannot serve it, hands its call to A instead of
//! declining A's requests ([`offer`]): A runs it at its next wait, nested in its own call as a
//! nested event, under the lock it holds. Meanwhile B waits without serving and its free
//! frames and owned worlds are A's ([`run_helps`]):
//!
//! 5. **The waiter keeps the call and its frames alive and does not use them.** B publishes
//!    the address of its `&mut dyn FnMut` and its free frames in a [`Help`] (under the
//!    doorbell's mutex), takes the frames off its own stack of holds and does not return from
//!    [`offer`] (so the closure and the frames stay alive and unused) until the help is
//!    withdrawn by B's CAS OFFERED → WITHDRAWN or ended by A (RAN or `NOT_RUN`, Release). A uses
//!    them only after its CAS OFFERED → RUNNING (Acquire) and until that store, so the two
//!    never overlap and every write of one happens before the other's next access. Frames
//!    busy for B (a call of B up its stack uses them) stay with B.
//!
//! B may be handed a call itself meanwhile, which can need B's own worlds. If A did not take
//! B's call yet, B withdraws it before it runs the other one, and hands it over anew after
//! that. If A runs it, B's waits take the worlds back as soon as A is done ([`reclaim`]).
//!
//! # Open worlds
//!
//! A thread that holds worlds for a plugin's callback (a command, a scheduled task, a plugin's
//! enable or disable, an event handler) and runs plugin code with them may block in that code on what the world's
//! callers do (a Java plugin waiting for its own threads to end), where it serves nothing. It
//! opens them for that code ([`Slot::open`], [`away`]); a thread that waits for one of them
//! takes it itself for one call while the holder runs plugin code outside host calls, and the
//! holder takes them back at each host call ([`back`]) and when the code ends:
//!
//! 6. **The holder keeps the borrow alive and does not use it while it is open.** [`Slot::open`]
//!    moves the `&mut` world into a local as a hold does (point 1) and publishes the local's
//!    address in the slot's state under its mutex; it takes the entry off again (under the
//!    mutex) before the local ends, after the gate is shut. The holder's gate is AWAY only
//!    while the holder runs plugin code that reaches the world only through host calls, and
//!    every host call shuts it first (CAS AWAY → SHUT, Acquire) and opens it again when it
//!    returns (Release). A taker reads the address under the slot's mutex and uses it only
//!    after its CAS AWAY → TAKEN (Acquire) under that mutex, until its Release store of AWAY;
//!    the holder neither shuts the gate nor takes the entry off while it is TAKEN. So holder
//!    and taker never use the world at the same time, and every write of one happens before
//!    the other's next access. While its gate is shut, the holder may reach a world it opened
//!    through the slot ([`Slot::call`]: a world it holds only by the borrow it opened, also one
//!    a call on a frame of its own opened, which keeps that frame busy meanwhile). An
//!    event handler ([`as_event`]) never opens its world as the whole world, and the taker
//!    learns of it ([`in_event_world`]): the step around the event may have taken entities out
//!    of the level, and a write that fires events could wait for a lock the handler holds.
//!    So does plugin code inside a host call or a hold ([`nested`]: a handler of an event the
//!    host call fires). It has a gate of its own: the one around the host call stays shut, and
//!    the world it opens is the one the host call lent it, borrowed until the handler returns.
//!    A host call that waits for a taker names the call that uses the world ([`Gate::taker`]).
//!    When that call waits for a plugin's lock the holder has, it hands its own call over
//!    (help, above); while it runs, the holder uses the taken world only through the frames
//!    handed with it ([`Slot::own_open`] refuses it).
//!
//! # Kept worlds
//!
//! Plugin code may block on a thread whose call no world it has open can answer (one that needs
//! the whole world, or an entity the step has out of it). Neither goes on then, and nothing
//! shows the wait. So a thread that has no worlds itself gives up ([`Refused::Kept`]) once the
//! same plugin code, in no host call meanwhile, kept the world for [`HANG_AFTER`]: its call did
//! nothing and fails, and the plugin code goes on.
//!
//! [`HANG_AFTER`]: crate::HANG_AFTER
//!
//! The protocol is model-checked with loom (`RUSTFLAGS="--cfg loom" cargo test -p
//! soulshale-handover --release`) and the thread tests run under Miri.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::bell::{self, Check, Doorbell, Target};
use crate::sync::{
    Arc, AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, Duration, Instant, Mutex,
    MutexGuard, Ordering, lock, now,
};
use crate::{IDLE_LEASE, Lend, Refused, Wait};

pub(crate) use help::{Handed, Help, needs_help, offer, reclaim, run_helps};

#[path = "handler.rs"]
mod handler;
#[path = "help.rs"]
mod help;
#[path = "open.rs"]
mod open;
#[path = "turn.rs"]
mod turn;

use handler::Kept;
pub(crate) use open::Gate;
use open::OpenWorld;
pub use open::{Back, away, back, nested, withdraw};
use turn::{Point, Rests, TURN};

/// The state of a world's slot shared by its owner and its callers.
#[derive(Debug)]
pub(crate) struct Core {
    /// The world's name, for the wait chains.
    pub(crate) name: String,
    /// Whether requests wait: the owner's one relaxed load at a safe point.
    pending: AtomicBool,
    /// When a step of the owner's tick may find a request it can serve ([`Core::is_due`]).
    look_at: AtomicU64,
    /// The start of [`Core::clock`].
    born: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    queue: VecDeque<Arc<Request>>,
    /// The doorbells of the threads holding the world in a hold, innermost last.
    holders: Vec<Arc<Doorbell>>,
    /// The doorbells of the threads that lend the world to generator threads only
    /// ([`Slot::hold_for_generators`]): for everyone else nobody holds it.
    loading: Vec<Arc<Doorbell>>,
    /// The doorbells of the threads owning the world outside of holds ([`Slot::own`]).
    owners: Vec<Arc<Doorbell>>,
    /// Wakes the owner when no hold has the world (a world thread between ticks).
    waker: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Whether the waker ran and the owner did not serve between its ticks since
    /// ([`Slot::serve`]): one wake-up of an owner waits at most.
    woken: bool,
    /// The callers that rest inside the owner's tick.
    rests: Rests,
    /// Raised by every request: the flag the owner's safe points check ([`Slot::raise`]).
    flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The scopes that opened the world ([`Slot::open`]), innermost last.
    open: Vec<OpenWorld>,
    closed: bool,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("queue", &self.queue.len())
            .field("holders", &self.holders.len())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl State {
    /// The waker of the owner, unless its last wake-up still waits.
    fn waker(&mut self) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        let waker = self.waker.clone().filter(|_| !self.woken)?;
        self.woken = true;
        Some(waker)
    }
}

impl Core {
    /// The thread holding the world in its innermost hold.
    pub(crate) fn holder(&self) -> Option<Arc<Doorbell>> {
        lock(&self.state).holders.last().cloned()
    }

    /// [`Core::holder`], else the thread owning the world outside of holds.
    pub(crate) fn holder_or_owner(&self) -> Option<Arc<Doorbell>> {
        let state = lock(&self.state);
        state.holders.last().or(state.owners.last()).cloned()
    }

    /// Queues `request` and wakes the world's holder or owner.
    fn post(&self, request: &Arc<Request>) -> Result<(), Refused> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(Refused::Closed);
        }
        state.queue.push_back(Arc::clone(request));
        self.pending.store(true, Ordering::Relaxed);
        self.expect(&state.rests, request);
        if let Some(flag) = &state.flag {
            // The owner that sees it raised sees `look_at` too.
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        Self::wake(state);
        Ok(())
    }

    /// Wakes the world's holder or owner for its queue.
    fn wake(mut state: MutexGuard<'_, State>) {
        let holder = state.holders.last().cloned();
        let owner = state.owners.last().cloned();
        let waker = holder.is_none().then(|| state.waker()).flatten();
        let loading = state.loading.clone();
        drop(state);
        for thread in loading {
            thread.ring();
        }
        if let Some(holder) = holder {
            holder.ring();
            return;
        }
        // The owner may be in a wait (it declines what it cannot serve) or between ticks.
        if let Some(owner) = owner {
            owner.ring();
        }
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Takes `request` off the queue; whether it was still there.
    fn take_back(&self, request: &Arc<Request>) -> bool {
        self.next(|r| Arc::ptr_eq(r, request)).is_some()
    }

    /// The first queued request `take` accepts.
    fn next(&self, take: impl Fn(&Arc<Request>) -> bool) -> Option<Arc<Request>> {
        let mut state = lock(&self.state);
        let at = state.queue.iter().position(take)?;
        let request = state.queue.remove(at);
        if state.queue.is_empty() {
            self.pending.store(false, Ordering::Relaxed);
        }
        request
    }
}

/// [`Request::phase`]: the caller waits.
const WAITING: u8 = 0;
/// The world is lent to the caller.
const LENT: u8 = 1;
/// The owner waits for the caller's plugin lock and cannot lend what it needs
/// ([`Refused::LockHolder`]).
const DECLINED: u8 = 2;
/// The slot was closed ([`Refused::Closed`]).
const CLOSED: u8 = 3;

/// The owner waits for a chunk load the calling generator makes ([`Refused::Generator`]).
const DECLINED_LOAD: u8 = 4;
/// The owner waits for the caller through a chain of waits and cannot lend what it needs
/// ([`Refused::Cycle`]).
const DECLINED_CYCLE: u8 = 5;
/// Not a phase the owner sets: plugin code kept the world too long ([`Refused::Kept`]).
const KEPT: u8 = 8;
/// Not a phase the owner sets: the caller took a world its holder opened ([`Slot::open`]).
const TOOK: u8 = 6;
/// Not a phase the owner sets either: the world is the caller's own again ([`reclaim`]).
const HERE: u8 = 7;

/// [`Request::lease`], low bits: the caller is inside a call on the world.
const IN_CALL: u64 = 0;
/// The caller is between calls; the lender may revoke. With epoch 0 an offer not taken yet.
const IDLE: u64 = 1;
/// The lender took the world back.
const REVOKED: u64 = 2;
/// The caller handed the world back.
const DONE: u64 = 3;

fn lease_state(word: u64) -> u64 {
    word & 3
}

fn lease_word(epoch: u64, state: u64) -> u64 {
    (epoch << 2) | state
}

/// A caller's request, and its lease once lent.
#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) core: Arc<Core>,
    phase: AtomicU8,
    /// The lease: epoch (counts calls) and state.
    lease: AtomicU64,
    /// The address of the lender's `&mut` world while lent ([`Frame::world`]).
    world: AtomicPtr<()>,
    /// Whether the lender lent the whole world ([`Frame::whole`]), set before LENT.
    lent_whole: AtomicBool,
    /// Whether it is a world its holder opened in an event handler ([`in_event_world`]).
    event: AtomicBool,
    /// The lender's doorbell, set before LENT.
    lender: Mutex<Option<Arc<Doorbell>>>,
    /// The lender takes the world back when the call on it ends ([`TURN`]).
    recalled: AtomicBool,
    pub(crate) caller: Arc<Doorbell>,
    /// Whether the caller is a generator thread ([`as_generator`]).
    generator: bool,
    /// The chunk jobs the caller runs one of ([`as_job`]), 0 for none.
    job: u64,
    /// Whether the caller has worlds of its own or is the server's thread ([`as_server`]).
    owner: bool,
    /// Whether the call needs the whole world, not a view of a step ([`Slot::call`]).
    pub(crate) whole: bool,
    /// The caller runs a call handed to it inside this wait ([`Covered`]).
    covered: AtomicBool,
    /// How often its cycle was left to a request for a whole world ([`LEFT`]).
    left: AtomicU32,
}

impl Request {
    fn lender(&self) -> Option<Arc<Doorbell>> {
        lock(&self.lender).clone()
    }

    /// Whether the caller made a call under the lease and is in none now: the lender has the
    /// world back or takes it as soon as another request waits for it ([`lend_to`]). A caller that waits
    /// for another world posted that request after its last call here ended, so whoever sees
    /// the request sees that too.
    pub(crate) fn between_calls(&self) -> bool {
        let word = self.lease.load(Ordering::Acquire);
        match lease_state(word) {
            IN_CALL => false,
            // With epoch 0 an offer not taken yet.
            IDLE => word >> 2 != 0,
            _ => true,
        }
    }

    /// Whether it is an offer its caller did not take yet.
    pub(crate) fn is_offer(&self) -> bool {
        self.lease.load(Ordering::Acquire) == lease_word(0, IDLE)
    }

    /// Whether its caller is inside a call on the world.
    pub(crate) fn in_call(&self) -> bool {
        lease_state(self.lease.load(Ordering::Acquire)) == IN_CALL
    }

    /// Whether its caller sleeps in the wait for it, not in a call or a lend nested in that wait.
    fn is_waited_for(request: &Arc<Request>) -> bool {
        !request.covered.load(Ordering::Acquire) && request.caller.waits_on(request)
    }

    /// Enters `IN_CALL` again under a lease; `Err` with the state found otherwise.
    fn resume(&self) -> Result<(), u64> {
        let word = self.lease.load(Ordering::Relaxed);
        if lease_state(word) != IDLE {
            return Err(lease_state(word));
        }
        self.lease
            .compare_exchange(
                word,
                lease_word(word >> 2, IN_CALL),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .map(drop)
            .map_err(lease_state)
    }

    /// Ends a lease that is between calls; the lender serves on.
    fn finish(&self) {
        let word = self.lease.load(Ordering::Relaxed);
        if lease_state(word) == IDLE
            && self
                .lease
                .compare_exchange(
                    word,
                    lease_word(0, DONE),
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .is_ok()
            && let Some(lender) = self.lender()
        {
            lender.ring();
        }
    }
}

/// Leaves `IN_CALL` when a call on a lent world ends, also by a panic.
struct EndCall<'a>(&'a Request);

impl Drop for EndCall<'_> {
    fn drop(&mut self) {
        // Only the caller writes the lease while it is IN_CALL.
        let epoch = self.0.lease.load(Ordering::Relaxed) >> 2;
        // A caller that calls on and on would leave the lender no moment to take the world back.
        let state = if self.0.recalled.load(Ordering::Relaxed) {
            DONE
        } else {
            IDLE
        };
        self.0
            .lease
            .store(lease_word(epoch + 1, state), Ordering::Release);
        if let Some(lender) = self.0.lender() {
            lender.ring();
        }
    }
}

/// A world a thread holds for a scope and may lend from its waits.
struct Frame {
    core: Arc<Core>,
    /// The address of the hold's `&mut L::World` local (module docs, point 1).
    world: *mut (),
    /// Whether it is the whole world, not a view of a step ([`Slot::hold`]).
    whole: bool,
    /// Whether it is lent to generator code only ([`Slot::hold_for_generators`]).
    generators: bool,
    busy: Cell<bool>,
    /// The call that uses it opened the world to plugin code ([`Slot::open`]): until that code
    /// ends, this thread's calls use the open world ([`Slot::own_open`]).
    opened: Cell<bool>,
    /// The request the world is lent to now ([`lend_to`]).
    lent: RefCell<Option<Arc<Request>>>,
}

impl Frame {
    /// Whether the frame may be lent to `request` when it is free.
    fn serves(&self, request: &Request) -> bool {
        (self.whole || !request.whole) && (!self.generators || request.generator)
    }

    /// Adds the thread of `bell` to those the slot's requests ring for this frame.
    fn enter(&self, bell: &Arc<Doorbell>) {
        self.holders(&mut lock(&self.core.state))
            .push(Arc::clone(bell));
    }

    /// Takes the thread of `bell` off again.
    fn leave(&self, state: &mut State, bell: &Arc<Doorbell>) {
        let holders = self.holders(state);
        if let Some(at) = holders.iter().rposition(|b| Arc::ptr_eq(b, bell)) {
            holders.remove(at);
        }
    }

    fn holders<'s>(&self, state: &'s mut State) -> &'s mut Vec<Arc<Doorbell>> {
        if self.generators {
            &mut state.loading
        } else {
            &mut state.holders
        }
    }

    /// Whether this thread can lend the world soon without waiting for anyone: the frame is
    /// free, or lent to a caller between its calls, whose lease the lender takes back when
    /// another request waits ([`lend_to`]).
    fn lends_soon(&self) -> bool {
        !self.busy.get()
            || self
                .lent
                .borrow()
                .as_ref()
                .is_some_and(|request| lease_state(request.lease.load(Ordering::Acquire)) == IDLE)
    }
}

/// Clears [`Frame::busy`] (and [`Frame::lent`]) when a use of the frame ends, also by a panic.
struct Busy<'a>(&'a Frame);

impl<'a> Busy<'a> {
    fn set(frame: &'a Frame) -> Busy<'a> {
        frame.busy.set(true);
        Busy(frame)
    }

    /// [`Busy::set`] for a lend of the frame's world to `request`.
    fn lend(frame: &'a Frame, request: &Arc<Request>) -> Busy<'a> {
        *frame.lent.borrow_mut() = Some(Arc::clone(request));
        Busy::set(frame)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.busy.set(false);
        self.0.lent.borrow_mut().take();
    }
}

/// This thread's state of holds and leases.
#[derive(Default)]
struct Local {
    /// The frames of this thread's live holds, innermost last (module docs, point 1).
    holds: RefCell<Vec<*const Frame>>,
    /// The leases this thread has on worlds of other threads.
    leases: RefCell<Vec<Arc<Request>>>,
    /// The worlds this thread owns without holding them in a frame ([`Slot::own`]).
    owned: RefCell<Vec<Arc<Core>>>,
    /// The calls this thread handed to other threads and waits for (module docs, help).
    handed: RefCell<Vec<Rc<Handed>>>,
    /// The request this thread waits for ([`Slot::call`]), whose lender a lend of this thread
    /// rings (crate docs of `lend`, liveness).
    waiting: RefCell<Option<Arc<Request>>>,
    generator: Cell<bool>,
    /// Whether this thread runs an event handler ([`as_event`]).
    event: Cell<bool>,
    /// Whether this thread's call uses a world another thread opened in an event handler
    /// ([`in_event_world`]).
    event_world: Cell<bool>,
    /// Whether this is the server's thread ([`as_server`]).
    server: Cell<bool>,
    /// The chunk jobs this thread runs one of ([`as_job`]), 0 for none.
    job: Cell<u64>,
    /// Whether this thread runs a part of a parallel tick phase ([`as_part`]).
    part: Cell<bool>,
    /// The gate of the worlds this thread opens ([`Slot::open`]), made at the first.
    gate: RefCell<Option<Arc<Gate>>>,
    /// The slots of the worlds this thread has open now.
    opened: RefCell<Vec<Arc<Core>>>,
    /// Whether this thread runs plugin code with its worlds open ([`away`]).
    away: Cell<bool>,
    /// How many host calls this thread is in ([`back`]).
    back: Cell<u32>,
    /// Whether this thread runs plugin code outside host calls ([`handler::Handler`]).
    plugin_code: Cell<bool>,
    /// The slots of the open worlds of other threads this thread uses now ([`Slot::call`]).
    took: RefCell<Vec<Arc<Core>>>,
}

impl Local {
    /// Whether others wait for this thread to go on with worlds it has, or with all of them (the
    /// server's thread).
    fn has_worlds(&self) -> bool {
        self.server.get()
            || !self.owned.borrow().is_empty()
            || !self.holds.borrow().is_empty()
            || !self.opened.borrow().is_empty()
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        // A thread that ends hands its leases back.
        for lease in self.leases.get_mut().drain(..) {
            lease.finish();
        }
    }
}

#[cfg(not(loom))]
std::thread_local! {
    static HOLDS: Local = Local::default();
}

#[cfg(loom)]
loom::thread_local! {
    static HOLDS: Local = Local::default();
}

/// Runs `f` with this thread's state, or not at all while the thread ends.
fn local<R>(f: impl FnOnce(&Local) -> R) -> Option<R> {
    HOLDS.try_with(f).ok()
}

/// A frame registered on a thread: in its holds, or in a help it took or offered. Every
/// address this module reads a frame from is one; such a frame is alive while registered.
fn registered<'a>(frame: *const Frame) -> &'a Frame {
    // SAFETY: a registered frame is alive (module docs, points 1 and 5), and the callers use it
    // only while it is registered.
    unsafe { &*frame }
}

/// The innermost frame of `core` this thread holds.
fn held(core: &Arc<Core>) -> Option<*const Frame> {
    local(|l| {
        l.holds
            .borrow()
            .iter()
            .rev()
            .copied()
            .find(|&frame| Arc::ptr_eq(&registered(frame).core, core))
    })
    .flatten()
}

/// How often a request for a view leaves its cycle to one for a whole world in it, before it is
/// declined itself: a write waits in the view's queue, while a read of a whole world has
/// other answers.
const LEFT: u32 = 8;

/// What [`serve_holds`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Served {
    /// It answered no request.
    Nothing,
    /// It answered none, and one it cannot serve may close a cycle: a thread on the way is
    /// about to look again, so this one does too.
    Unsure,
    /// It answered some.
    Answered,
}

/// Lends the worlds this thread holds to the threads that wait for them, and declines the
/// requests a wait cannot serve without waiting for them forever: those for a world this
/// thread owns but cannot lend them now (no free frame, or only the view of a step for a call
/// that needs the whole world), from the thread it waits for (`waiting_for`, the holder of a
/// lock), from a thread it waits for through a chain of waits ([`bell::waited_for`]) or, in a
/// synchronous chunk load, from the generator threads that run one of its chunk jobs (`jobs`,
/// 0: any), also for a world it holds for them alone ([`Slot::hold_for_generators`]). A lock wait
/// that hands its call to the lock's holder (`helps`) and a cycle a help ends decline nothing:
/// they wait for the help (module docs, help). A cycle declines only while every thread of it
/// sleeps in its wait and nothing rang one of them ([`bell::waited_for`]): a call that is about
/// to end, or a world about to be lent, costs nobody a request.
pub(crate) fn serve_holds(wait: Wait, waiting_for: Option<u64>, jobs: u64, helps: bool) -> Served {
    let mut served = reclaim();
    let lends = end_lends();
    if wait == Wait::Lent && lends == Served::Answered {
        // This wait's own lend may be the one that ended: it looks first. Lending the freed
        // frame in here would nest a lend in the last one for every request that waits.
        return Served::Answered;
    }
    served |= lends == Served::Answered;
    let count = local(|l| l.holds.borrow().len()).unwrap_or(0);
    for i in (0..count).rev() {
        let Some(frame) = local(|l| l.holds.borrow().get(i).copied()).flatten() else {
            continue;
        };
        let frame = registered(frame);
        if !frame.busy.get() && frame.core.pending.load(Ordering::Relaxed) {
            served |= serve_frame(frame, Point::Wait);
        }
    }
    let owned: Vec<Arc<Core>> = local(|l| {
        let mut cores: Vec<Arc<Core>> = l
            .owned
            .borrow()
            .iter()
            .filter(|core| core.pending.load(Ordering::Relaxed))
            .cloned()
            .collect();
        // A world this thread borrowed is not its own, but only it can answer the chunk jobs
        // it waits for.
        for &frame in l.holds.borrow().iter() {
            let frame = registered(frame);
            if frame.generators
                && frame.core.pending.load(Ordering::Relaxed)
                && !cores.iter().any(|core| Arc::ptr_eq(core, &frame.core))
            {
                cores.push(Arc::clone(&frame.core));
            }
        }
        cores
    })
    .unwrap_or_default();
    let chunks = wait == Wait::ChunkLoad;
    let me = bell::bell();
    // Walked outside the slots' locks, only when a request waits that this thread cannot serve
    // now, and anew once a request was declined: that ended its cycle.
    let mut chain: Option<bell::Chain> = None;
    let [helped, unsure, left] = [const { Cell::new(false) }; 3];
    unsure.set(lends == Served::Unsure);
    for core in owned {
        // The free frame of this thread that lends the world, if any.
        let lends = held(&core)
            .map(registered)
            .filter(|frame| frame.lends_soon());
        if lends.is_some_and(|frame| frame.whole && !frame.generators) {
            continue;
        }
        loop {
            let walked = chain.get_or_insert_with(|| bell::waited_for(&me));
            let declined = Cell::new(DECLINED_CYCLE);
            let request = core.next(|r| {
                if lends.is_some_and(|frame| frame.serves(r)) {
                    return false;
                }
                if chunks && r.generator && (jobs == 0 || r.job == jobs) {
                    declined.set(DECLINED_LOAD);
                    return true;
                }
                let holder = Some(r.caller.rank) == waiting_for && !helps;
                match walked.find(r.caller.rank) {
                    _ if holder => {}
                    Some(false) => {}
                    Some(true) => {
                        helped.set(true);
                        return false;
                    }
                    None => {
                        unsure.set(unsure.get() || walked.unsure);
                        return false;
                    }
                }
                declined.set(if holder { DECLINED } else { DECLINED_CYCLE });
                // What rang this thread may end its wait, and so may what its caller runs or
                // lends inside the wait for the request.
                let sure = !me.is_rung() && Request::is_waited_for(r);
                let leaves = sure
                    && !(holder || r.whole || walked.wholes.is_empty())
                    && r.left.fetch_add(1, Ordering::Relaxed) < LEFT;
                left.set(left.get() || leaves);
                unsure.set(unsure.get() || !sure || leaves);
                sure && !leaves
            });
            let Some(request) = request else {
                break;
            };
            answer(&request, declined.get());
            served = true;
            if declined.get() != DECLINED_LOAD {
                chain = None;
            }
        }
    }
    // A help ends the cycle: the lock waits on the way look again whether their holder waits
    // for them. So do the owners asked for a whole world.
    if let Some(chain) = &chain {
        let helped = chain.helped.iter().filter(|_| helped.get());
        let left = chain.wholes.iter().filter(|_| left.get());
        helped.chain(left).for_each(|bell| bell.ring());
    }
    match (served, unsure.get()) {
        (true, _) => Served::Answered,
        (false, true) => Served::Unsure,
        (false, false) => Served::Nothing,
    }
}

/// Answers a waiting request without a world.
fn answer(request: &Request, phase: u8) {
    request.phase.store(phase, Ordering::Release);
    request.caller.ring();
}

/// Lends the frame's world for one turn to the requests queued for it that it can serve, one
/// after another ([`Frame::serves`]: a view of a step serves no call that needs the whole
/// world). Returns whether it lent it.
fn serve_frame(frame: &Frame, point: Point) -> bool {
    frame.core.turn(frame, &bell::bell(), point)
}

/// Lends the frame's world to `request` and waits until the lease ends, serving this
/// thread's other holds meanwhile.
fn lend_to(frame: &Frame, request: &Arc<Request>) {
    let _busy = Busy::lend(frame, request);
    let me = bell::bell();
    let _lending = Lending::start(&me);
    *lock(&request.lender) = Some(Arc::clone(&me));
    request.world.store(frame.world, Ordering::Relaxed);
    request.lent_whole.store(frame.whole, Ordering::Relaxed);
    request.lease.store(lease_word(0, IDLE), Ordering::Relaxed);
    // Publishes the address and the offer (module docs, point 2).
    request.phase.store(LENT, Ordering::Release);
    request.caller.ring();
    let started = now();
    let mut idle_since = None;
    bell::wait_for(
        Wait::Lent,
        Some(Target::Lent(Arc::clone(request))),
        None,
        || {
            let word = request.lease.load(Ordering::Acquire);
            let over = now().duration_since(started) >= TURN;
            match lease_state(word) {
                DONE | REVOKED => return Check::Done(()),
                IDLE => {}
                _ => {
                    if over {
                        request.recalled.store(true, Ordering::Relaxed);
                    }
                    idle_since = None;
                    return Check::Sleep(crate::REPORT_AFTER);
                }
            }
            let revoke = if word >> 2 == 0 {
                match withdraws(&me, request) {
                    Some(withdraws) => withdraws,
                    None => return Check::Sleep(bell::LOOK_AGAIN),
                }
            } else {
                let at = now();
                let since = match idle_since {
                    Some((epoch, since)) if epoch == word >> 2 => since,
                    _ => idle_since.insert((word >> 2, at)).1,
                };
                let idle = at.duration_since(since);
                // Others wait, the lease lasted long enough, or the caller has been idle long
                // enough: take the world back.
                if !over && idle < IDLE_LEASE && !frame.core.pending.load(Ordering::Relaxed) {
                    return Check::Sleep(IDLE_LEASE.saturating_sub(idle));
                }
                true
            };
            if !revoke {
                return Check::Sleep(crate::REPORT_AFTER);
            }
            match request.lease.compare_exchange(
                word,
                lease_word(word >> 2, REVOKED),
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => Check::Done(()),
                Err(_) => Check::Sleep(Duration::ZERO),
            }
        },
    );
}

/// Whether the lender `me` withdraws an offer its caller did not take yet (module docs,
/// liveness); `None`: not now, but nothing rings when that changes (the caller's own offer is
/// taken).
fn withdraws(me: &Doorbell, request: &Request) -> Option<bool> {
    let lending = request.caller.lending.load(Ordering::SeqCst) > 0;
    let withdraws = request.covered.load(Ordering::Acquire)
        || lending && (me.rank > request.caller.rank || request.caller.lent_is_used());
    (withdraws || !lending).then_some(withdraws)
}

/// Ends the lends of this thread that are over or that their own waits would end now
/// ([`lend_to`]): a call handed to this thread runs inside such a wait, which looks again only
/// after that call, while the call may wait for a thread that waits for the lent world. The
/// frames are free then. [`Served::Answered`] when it ended any.
pub(crate) fn end_lends() -> Served {
    let me = bell::bell();
    let mut ended = Served::Nothing;
    let holds = local(|l| l.holds.borrow().clone()).unwrap_or_default();
    for frame in holds.into_iter().map(registered) {
        let Some(request) = frame.lent.borrow().clone() else {
            continue;
        };
        let word = request.lease.load(Ordering::Acquire);
        let revoke = match lease_state(word) {
            IN_CALL => continue,
            IDLE if word >> 2 == 0 => {
                let withdraws = withdraws(&me, &request);
                if withdraws.is_none() && ended == Served::Nothing {
                    ended = Served::Unsure;
                }
                withdraws == Some(true)
            }
            IDLE => frame.core.pending.load(Ordering::Relaxed),
            _ => false,
        };
        if end_lend(frame, &request, word, revoke) {
            ended = Served::Answered;
        }
    }
    ended
}

/// Ends the lend of `frame` to `request`, whose lease was `word` and not in a call, when it is
/// over or, with `revoke`, idle still; whether the frame is free now.
fn end_lend(frame: &Frame, request: &Request, word: u64, revoke: bool) -> bool {
    let over = lease_state(word) != IDLE
        || revoke
            && request
                .lease
                .compare_exchange(
                    word,
                    lease_word(word >> 2, REVOKED),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                )
                .is_ok();
    if over {
        frame.lent.borrow_mut().take();
        frame.busy.set(false);
    }
    over
}

/// Takes the world of `frame` back for a call of this thread on it, which runs inside the wait of
/// the lend (a call handed to this thread); whether the frame is free now. Not from a caller that
/// uses the world: that call may itself wait for the end of the one handed over.
fn take_back(frame: &Frame) -> bool {
    let Some(request) = frame.lent.borrow().clone() else {
        return false;
    };
    let word = request.lease.load(Ordering::Acquire);
    lease_state(word) != IN_CALL && end_lend(frame, &request, word, true)
}

/// Counts a lend of this thread while it waits for its world to come back, and rings the
/// lender of the world this thread waits for, which may withdraw its offer now (module docs,
/// liveness).
struct Lending<'a>(&'a Doorbell);

impl<'a> Lending<'a> {
    fn start(me: &'a Doorbell) -> Lending<'a> {
        me.lending.fetch_add(1, Ordering::SeqCst);
        let lender = local(|l| l.waiting.borrow().as_ref().and_then(|r| r.lender())).flatten();
        if let Some(lender) = lender {
            lender.ring();
        }
        Lending(me)
    }
}

impl Drop for Lending<'_> {
    fn drop(&mut self) {
        self.0.lending.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Registers a frame on this thread and its holder on the slot; unregisters on drop.
struct Registered<'a>(&'a Frame, Arc<Doorbell>);

impl<'a> Registered<'a> {
    fn new(frame: &'a Frame) -> Registered<'a> {
        local(|l| l.holds.borrow_mut().push(std::ptr::from_ref(frame)));
        let bell = bell::bell();
        frame.enter(&bell);
        Registered(frame, bell)
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        let waker = {
            let mut state = lock(&self.0.core.state);
            self.0.leave(&mut state, &self.1);
            // Requests the hold was rung for but did not serve (its wait ended first) go to
            // the owner's next wake-up, as if nobody had held the world.
            // (A hold for generator threads kept no request from it.)
            let left = !self.0.generators && state.holders.is_empty() && !state.queue.is_empty();
            left.then(|| state.waker()).flatten()
        };
        if let Some(waker) = waker {
            waker();
        }
        let me = std::ptr::from_ref(self.0);
        local(|l| {
            let mut holds = l.holds.borrow_mut();
            if let Some(at) = holds.iter().rposition(|&f| std::ptr::eq(f, me)) {
                holds.remove(at);
            }
        });
    }
}

/// The world behind a frame's address, for the duration of one call.
///
/// # Safety
///
/// `world` is the [`Frame::world`] of a frame of a [`Slot<L>`] whose world this thread may use
/// now: a frame of its own it marked `busy`, or a lend whose lease it holds `IN_CALL` (module
/// docs, point 2). The reference must not outlive that.
unsafe fn world_of<'x, L: Lend>(world: *mut ()) -> &'x mut L::World<'x> {
    // SAFETY: guaranteed by the caller: the address of a live `&mut L::World` nobody else
    // uses now; the shorter lifetime is the call's (module docs, point 3).
    unsafe { &mut **world.cast::<&'x mut L::World<'x>>() }
}

/// The world handover slot of one world ([crate docs](crate)).
pub struct Slot<L: Lend> {
    core: Arc<Core>,
    lend: PhantomData<fn(L)>,
}

impl<L: Lend> std::fmt::Debug for Slot<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Slot")
            .field("world", &self.core.name)
            .field("pending", &self.pending())
            .finish()
    }
}

impl<L: Lend> Slot<L> {
    /// The slot of the world named `name` (for the wait chains).
    pub fn new(name: impl Into<String>) -> Slot<L> {
        Slot {
            core: Arc::new(Core {
                name: name.into(),
                pending: AtomicBool::new(false),
                look_at: AtomicU64::new(0),
                born: now(),
                state: Mutex::new(State::default()),
            }),
            lend: PhantomData,
        }
    }

    /// Sets how a request wakes the owner while no hold has the world: a world thread between
    /// ticks then calls [`Slot::serve`] with its whole world.
    /// Requests that wait already wake it at once.
    pub fn wake_with(&self, waker: impl Fn() + Send + Sync + 'static) {
        let waker: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(waker);
        let waiting = {
            let mut state = lock(&self.core.state);
            state.waker = Some(std::sync::Arc::clone(&waker));
            state.woken = !state.queue.is_empty() && state.holders.is_empty();
            state.woken
        };
        if waiting {
            waker();
        }
    }

    /// Sets the flag every request raises: the one the owner's safe points check before they
    /// call [`Slot::serve`] (shared with the world's other work for its safe points).
    pub fn raise(&self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        lock(&self.core.state).flag = Some(flag);
    }

    /// Whether a thread waits for the world (one relaxed load, for the owner's safe points).
    #[inline]
    pub fn pending(&self) -> bool {
        self.core.pending.load(Ordering::Relaxed)
    }

    /// Between the ticks of the world's owner, for each wake-up through its waker
    /// ([`Slot::wake_with`]): lends `world` for one turn (module `turn`) to the threads that wait for
    /// it, one after another. When some are left, the waker runs again, so what else the owner
    /// was sent (a tick, the stop) comes in between. `whole`: `world` is the whole world, not the
    /// view of a step, which does not serve calls that need the whole world.
    pub fn serve(&self, world: &mut L::World<'_>, whole: bool) {
        lock(&self.core.state).woken = false;
        if self.pending() {
            self.serve_now(world, whole, Point::Between);
        }
    }

    /// A safe point inside the owner's tick: [`Slot::serve`] for the threads that do not rest
    /// (module `turn`): however many wait, most of the tick stays the owner's. One relaxed load when
    /// nobody waits. Returns whether some are left that a later step of the tick can serve.
    #[inline]
    pub fn serve_in_tick(&self, world: &mut L::World<'_>, whole: bool) -> bool {
        if !self.pending() {
            return false;
        }
        if whole || self.core.is_due() {
            self.serve_now(world, whole, Point::Tick);
        }
        self.core.rests()
    }

    #[cold]
    #[inline(never)]
    fn serve_now(&self, world: &mut L::World<'_>, whole: bool, point: Point) {
        self.hold(world, whole, || {
            if let Some(frame) = held(&self.core) {
                serve_frame(registered(frame), point);
            }
        });
    }

    /// Runs `f` while this thread holds `world` for the slot: the waits inside `f`
    /// ([`owner_wait`](crate::owner_wait)) lend it to the threads that wait for it, and calls
    /// of this thread on the slot use it at once. `whole` as for [`Slot::serve`].
    pub fn hold<R>(&self, world: &mut L::World<'_>, whole: bool, f: impl FnOnce() -> R) -> R {
        self.hold_frame(world, whole, false, f)
    }

    /// [`Slot::hold`] during a synchronous chunk load: `world` is lent only to generator code
    /// ([`as_generator`]), on other threads or on this one, also to that of other worlds' chunk
    /// jobs (two worlds may each load a chunk whose generator asks the other one). The load is
    /// in the middle of a step, so every other request waits for the owner's safe points as if
    /// this thread did not hold the world.
    pub fn hold_for_generators<R>(
        &self,
        world: &mut L::World<'_>,
        whole: bool,
        f: impl FnOnce() -> R,
    ) -> R {
        self.hold_frame(world, whole, true, f)
    }

    fn hold_frame<R>(
        &self,
        world: &mut L::World<'_>,
        whole: bool,
        generators: bool,
        f: impl FnOnce() -> R,
    ) -> R {
        let mut world = world;
        let frame = Frame {
            core: Arc::clone(&self.core),
            world: (&raw mut world).cast(),
            whole,
            generators,
            busy: Cell::new(false),
            opened: Cell::new(false),
            lent: RefCell::new(None),
        };
        let _registered = Registered::new(&frame);
        f()
    }

    /// Whether this thread holds the world ([`Slot::hold`]).
    pub fn held(&self) -> bool {
        held(&self.core).is_some()
    }

    /// Marks this thread as the world's owner until the guard drops, for a thread that has
    /// the world but not in a [`Slot::hold`] (a world thread during its tick): calls of this
    /// thread on the slot are refused instead of waiting for themselves, and its synchronous
    /// chunk loads decline the world's generator threads ([`Refused::Generator`]).
    pub fn own(&self) -> Owned {
        local(|l| l.owned.borrow_mut().push(Arc::clone(&self.core)));
        let bell = bell::bell();
        lock(&self.core.state).owners.push(Arc::clone(&bell));
        Owned {
            core: Arc::clone(&self.core),
            bell,
            thread: PhantomData,
        }
    }

    /// Runs `f` with the world from a thread that may not own it: at once when this thread
    /// holds it or has a lease on it; otherwise it waits until the owner lends it (serving
    /// what this thread holds meanwhile). The lease stays after the call ([crate docs](crate)).
    /// `whole`: the call needs the whole world; it waits for a point that has it. `f` gets
    /// whether the world it got is whole (`false`: the view of a step).
    ///
    /// A part of a parallel tick phase ([`as_part`]) is refused: its thread's owner waits for
    /// it without serving, so it must not wait for a world.
    pub fn call<R>(
        &self,
        whole: bool,
        f: impl for<'x> FnOnce(&'x mut L::World<'x>, bool) -> R,
    ) -> Result<R, Refused> {
        if local(|l| l.part.get()) == Some(true) {
            debug_assert!(
                false,
                "a part of a parallel tick phase asks for {}",
                self.core.name
            );
            return Err(Refused::Reentrant);
        }
        if let Some(frame) = held(&self.core) {
            let frame = registered(frame);
            if frame.opened.get() {
                let used = local(|l| l.took.borrow().iter().any(|c| Arc::ptr_eq(c, &self.core)));
                let own = (used == Some(false))
                    .then(|| self.own_open(whole))
                    .flatten();
                return own.map(|own| own.run::<L, R>(f)).ok_or(Refused::Reentrant);
            }
            if (whole && !frame.whole) || (frame.busy.get() && !take_back(frame)) {
                return Err(Refused::Reentrant);
            }
            let _busy = Busy::set(frame);
            let _world = UsedWorld::set(false);
            // SAFETY: a frame of this slot this thread marked busy (module docs, point 2).
            return Ok(f(unsafe { world_of::<L>(frame.world) }, frame.whole));
        }
        if local(|l| l.took.borrow().iter().any(|c| Arc::ptr_eq(c, &self.core))) == Some(true) {
            return Err(Refused::Reentrant);
        }
        // A world this thread opened and reaches only through its slot now (sequential
        // dimensions: an idle world its callback opened).
        if let Some(own) = self.own_open(whole) {
            return Ok(own.run::<L, R>(f));
        }
        if let Some(lease) = self.lease() {
            if whole && !lease.lent_whole.load(Ordering::Relaxed) {
                lease.finish();
                drop_lease(&lease);
            } else {
                match lease.resume() {
                    Ok(()) => return Ok(run::<L, R>(&lease, f)),
                    Err(IN_CALL) => return Err(Refused::Reentrant),
                    Err(_) => drop_lease(&lease),
                }
            }
        }
        if local(|l| l.owned.borrow().iter().any(|c| Arc::ptr_eq(c, &self.core))) == Some(true) {
            return Err(Refused::Reentrant);
        }
        if let Some(took) = self.take_open(whole, None) {
            return Ok(took.run::<L, R>(f));
        }
        if reclaim() {
            return self.call(whole, f);
        }
        loop {
            let request = self.request(whole);
            // In the wait chains before the owner sees the request: it looks whether the
            // holder of a lock it waits for waits for it (module docs, help).
            let watch = bell::Watch::new(
                Wait::Handover,
                Some(Target::World(Arc::clone(&request))),
                None,
                None,
            );
            self.core.post(&request)?;
            let previous = local(|l| l.waiting.replace(Some(Arc::clone(&request)))).flatten();
            let mut took = None;
            let mut kept = Kept::default();
            let phase = bell::wait_watched(watch, || match request.phase.load(Ordering::Acquire) {
                // Its own world, back from the thread it handed a call to ([`reclaim`]).
                WAITING if self.is_here() && self.core.take_back(&request) => Check::Done(HERE),
                // A world its holder opened while it runs plugin code: taken at once.
                WAITING => match self.take_open(whole, Some(&request)) {
                    Some(t) => {
                        took = Some(t);
                        Check::Done(TOOK)
                    }
                    // Others wait for the worlds of an owner: only a plugin's thread gives up.
                    None if !request.owner
                        && kept.too_long(&self.core)
                        && self.core.take_back(&request) =>
                    {
                        Check::Done(KEPT)
                    }
                    None => Check::Sleep(crate::REPORT_AFTER),
                },
                // Take the offer; a withdrawn one means asking again.
                LENT => Check::Done(request.resume().map_or(WAITING, |()| LENT)),
                phase => Check::Done(phase),
            });
            local(|l| l.waiting.replace(previous));
            if let Some(took) = took {
                return Ok(took.run::<L, R>(f));
            }
            match phase {
                LENT => {
                    local(|l| l.leases.borrow_mut().push(Arc::clone(&request)));
                    return Ok(run::<L, R>(&request, f));
                }
                DECLINED => return Err(Refused::LockHolder),
                DECLINED_LOAD => return Err(Refused::Generator),
                DECLINED_CYCLE => return Err(Refused::Cycle),
                CLOSED => return Err(Refused::Closed),
                KEPT => return Err(Refused::Kept),
                HERE => return self.call(whole, f),
                _ => {}
            }
        }
    }

    /// Whether this thread holds or owns the world itself.
    fn is_here(&self) -> bool {
        held(&self.core).is_some()
            || local(|l| l.owned.borrow().iter().any(|c| Arc::ptr_eq(c, &self.core))) == Some(true)
    }

    /// A new request of this thread for the world.
    fn request(&self, whole: bool) -> Arc<Request> {
        Arc::new(Request {
            core: Arc::clone(&self.core),
            phase: AtomicU8::new(WAITING),
            lease: AtomicU64::new(lease_word(0, IDLE)),
            world: AtomicPtr::new(std::ptr::null_mut()),
            lent_whole: AtomicBool::new(false),
            event: AtomicBool::new(false),
            lender: Mutex::new(None),
            recalled: AtomicBool::new(false),
            caller: bell::bell(),
            generator: local(|l| l.generator.get()).unwrap_or(false),
            job: local(|l| l.job.get()).unwrap_or(0),
            owner: local(Local::has_worlds).unwrap_or(false),
            whole,
            covered: AtomicBool::new(false),
            left: AtomicU32::new(0),
        })
    }

    /// This thread's lease on the slot.
    fn lease(&self) -> Option<Arc<Request>> {
        local(|l| {
            l.leases
                .borrow()
                .iter()
                .find(|r| Arc::ptr_eq(&r.core, &self.core))
                .cloned()
        })
        .flatten()
    }

    /// Refuses every waiting and every later request ([`Refused::Closed`]): the world is
    /// unloaded. The owner calls it while it has the world, so nothing is lent.
    pub fn close(&self) {
        let mut state = lock(&self.core.state);
        state.closed = true;
        let queue = std::mem::take(&mut state.queue);
        self.core.pending.store(false, Ordering::Relaxed);
        drop(state);
        for request in queue {
            answer(&request, CLOSED);
        }
    }
}

impl<L: Lend> Drop for Slot<L> {
    fn drop(&mut self) {
        self.close();
    }
}

/// Runs `f` on the world lent under `lease`, which this thread holds `IN_CALL`.
fn run<L: Lend, R>(lease: &Request, f: impl for<'x> FnOnce(&'x mut L::World<'x>, bool) -> R) -> R {
    let _end = EndCall(lease);
    let world = lease.world.load(Ordering::Relaxed);
    let whole = lease.lent_whole.load(Ordering::Relaxed);
    let _world = UsedWorld::set(lease.event.load(Ordering::Relaxed));
    // SAFETY: the lease is IN_CALL for this thread, entered with Acquire after the lender
    // published the address (module docs, point 2), or the call took an open world, whose
    // gate this thread holds TAKEN since its Acquire CAS, or one this thread opened itself
    // while its gate is shut (point 6); `L` is the slot's family (point 3).
    f(unsafe { world_of::<L>(world) }, whole)
}

/// A thread's ownership of a world outside of holds ([`Slot::own`]); it stays on the thread.
#[derive(Debug)]
#[must_use = "the thread owns the world only while the guard lives"]
pub struct Owned {
    core: Arc<Core>,
    bell: Arc<Doorbell>,
    thread: PhantomData<*const ()>,
}

impl Drop for Owned {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.core.state);
            if let Some(at) = state
                .owners
                .iter()
                .rposition(|b| Arc::ptr_eq(b, &self.bell))
            {
                state.owners.remove(at);
            }
        }
        local(|l| {
            let mut owned = l.owned.borrow_mut();
            if let Some(at) = owned.iter().rposition(|c| Arc::ptr_eq(c, &self.core)) {
                owned.remove(at);
            }
        });
    }
}

/// Hands back every lease of this thread that is between calls: its callback ended, so the
/// owners need not wait for the idle timeout ([`IDLE_LEASE`]).
pub fn end_leases() {
    let leases = local(|l| std::mem::take(&mut *l.leases.borrow_mut())).unwrap_or_default();
    let mut kept = Vec::new();
    for lease in leases {
        lease.finish();
        if lease_state(lease.lease.load(Ordering::Relaxed)) == IN_CALL {
            kept.push(lease);
        }
    }
    if !kept.is_empty() {
        local(|l| l.leases.borrow_mut().extend(kept));
    }
}

/// Runs `f` as a generator thread: a synchronous chunk load of a world's owner declines its
/// requests for that world instead of waiting for it ([`Refused::Generator`]).
pub fn as_generator<R>(f: impl FnOnce() -> R) -> R {
    with_flag(|l| &l.generator, f)
}

/// Runs `f`, the loop of the server's thread: every world waits for it, also while it has none of
/// them, so inside their ticks it gets one before threads that only read.
pub fn as_server<R>(f: impl FnOnce() -> R) -> R {
    with_flag(|l| &l.server, f)
}

/// Runs `f`, an event handler: the worlds it opens ([`Slot::open`]) are a step's, whose event
/// may have come while parts of the world are out of it, and lend no write that applies at once
/// ([`in_event_world`]).
pub fn as_event<R>(f: impl FnOnce() -> R) -> R {
    with_flag(|l| &l.event, f)
}

/// Whether the call this thread runs on a world ([`Slot::call`]) has one that another thread
/// opened in an event handler ([`as_event`]). What it does not find there may only be out of the
/// world until the step ends, and it must not write there at once: a write's own events could
/// wait for a lock the handler holds.
pub fn in_event_world() -> bool {
    local(|l| l.event_world.get()) == Some(true)
}

/// Sets [`in_event_world`] for a call on a world, and restores it when that ends.
struct UsedWorld(bool);

impl UsedWorld {
    fn set(event: bool) -> UsedWorld {
        UsedWorld(local(|l| l.event_world.replace(event)).unwrap_or(false))
    }
}

impl Drop for UsedWorld {
    fn drop(&mut self) {
        local(|l| l.event_world.set(self.0));
    }
}

/// Whether this thread runs generator code ([`as_generator`]).
pub fn generating() -> bool {
    local(|l| l.generator.get()) == Some(true)
}

/// Runs `f` as a part of a parallel tick phase: its calls on slots are refused (see
/// [`Slot::call`]).
pub fn as_part<R>(f: impl FnOnce() -> R) -> R {
    with_flag(|l| &l.part, f)
}

/// Runs `f` with a flag of this thread set, then restores it, also on unwind.
fn with_flag<R>(flag: fn(&Local) -> &Cell<bool>, f: impl FnOnce() -> R) -> R {
    struct Restore(fn(&Local) -> &Cell<bool>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            local(|l| (self.0)(l).set(self.1));
        }
    }
    let _restore = Restore(flag, local(|l| flag(l).replace(true)).unwrap_or(false));
    f()
}

/// Forgets the lease this thread held on a world.
fn drop_lease(lease: &Arc<Request>) {
    local(|l| l.leases.borrow_mut().retain(|r| !Arc::ptr_eq(r, lease)));
}

/// Runs `f` as a chunk job run with `jobs` (a key of the world's chunk system, not 0): a
/// synchronous load that waits for these jobs ([`PollingWait::for_jobs`](crate::PollingWait))
/// declines the calls of its generator code; other loads let it wait.
pub fn as_job<R>(jobs: u64, f: impl FnOnce() -> R) -> R {
    struct Restore(u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            local(|l| l.job.set(self.0));
        }
    }
    let _restore = Restore(local(|l| l.job.replace(jobs)).unwrap_or(0));
    f()
}
