//! Open worlds (module docs of `lend`, point 6): worlds a thread holds at a safe point and
//! opens while it runs plugin code, which a thread that waits for one takes for its call.

use std::marker::PhantomData;

use super::{
    Check, Core, Frame, IN_CALL, Lend, Local, Request, Slot, Wait, bell, held, lease_word, local, lock,
    registered, run,
};
use crate::bell::{Doorbell, Target};
use crate::sync::{Arc, AtomicBool, AtomicPtr, AtomicU8, Mutex, Ordering, fence};

use super::handler::Handler;

/// [`Gate::state`]: the thread that opened worlds runs its own code (a host call, or before
/// or after [`away`]); nobody else may use them.
pub(super) const SHUT: u8 = 0;
/// It runs plugin code outside host calls ([`away`]): a thread that waits for one of its open
/// worlds may take it.
pub(super) const AWAY: u8 = 1;
/// A thread uses one of its open worlds for one call.
pub(super) const TAKEN: u8 = 2;

/// Whether the worlds a thread opened may be taken now (module docs, point 6). One per
/// thread, shared by the worlds it opens.
#[derive(Debug)]
pub(crate) struct Gate {
    state: AtomicU8,
    /// Whether the holder waits to shut it ([`shut`]): nobody takes a world then, or threads that
    /// take one after another would leave the holder no moment to.
    wanted: AtomicBool,
    /// Whether a thread took a world of an event handler since the holder's last host call
    /// ([`Back::was_taken`]).
    used: AtomicBool,
    /// The call that uses one of the worlds: whom the holder waits for while it shuts the gate.
    taker: Mutex<Option<Arc<Request>>>,
    /// The thread that opened the worlds: a taker rings it when it gives a world back.
    holder: Arc<Doorbell>,
}

impl Gate {
    fn new() -> Arc<Gate> {
        Arc::new(Gate {
            state: AtomicU8::new(SHUT),
            wanted: AtomicBool::new(false),
            used: AtomicBool::new(false),
            taker: Mutex::new(None),
            holder: bell::bell(),
        })
    }

    /// The call that uses one of the worlds now.
    pub(crate) fn taker(&self) -> Option<Arc<Request>> {
        lock(&self.taker).clone()
    }

    /// Whether only the holder may use the worlds now.
    fn is_shut(&self) -> bool {
        self.state.load(Ordering::Acquire) == SHUT
    }
}

/// A world a thread opened ([`Slot::open`]), in the slot's state while the scope lasts.
#[derive(Debug)]
pub(super) struct OpenWorld {
    /// The address of the scope's `&mut L::World` local, as [`Frame::world`].
    world: AtomicPtr<()>,
    /// Whether other threads get it as the whole world, not as a view of a step.
    whole: bool,
    /// The same for the calls of the thread that opened it.
    own_whole: bool,
    /// Whether an event handler opened it ([`super::as_event`]).
    event: bool,
    gate: Arc<Gate>,
}

impl OpenWorld {
    /// The thread that opened it.
    pub(super) fn holder(&self) -> &Arc<Doorbell> {
        &self.gate.holder
    }
}

impl<L: Lend> Slot<L> {
    /// Runs `f` with `world` open (module docs, point 6): while this thread runs plugin code
    /// inside `f` ([`away`]) outside host calls ([`back`]), a thread that waits for the world
    /// takes it for its call itself, so plugin code that blocks on such a thread (a Java
    /// plugin waiting for its own threads to end, or for a lock one of them holds) does not
    /// hang. `whole` as for [`Slot::serve`]; an event handler ([`super::as_event`]) and code
    /// inside a host call or a hold ([`nested`]) never open the whole world: what is around
    /// them is not over. The calls of this thread get it as it is.
    pub fn open<R>(&self, world: &mut L::World<'_>, whole: bool, f: impl FnOnce() -> R) -> R {
        let event = nested() || local(|l| l.event.get()) == Some(true);
        let _level = Level::enter();
        let gate = local(|l| Arc::clone(l.gate.borrow_mut().get_or_insert_with(Gate::new)));
        let Some(gate) = gate else {
            return f();
        };
        let mut world = world;
        let address: *mut () = (&raw mut world).cast();
        lock(&self.core.state).open.push(OpenWorld {
            world: AtomicPtr::new(address),
            whole: whole && !event,
            own_whole: whole,
            event,
            gate,
        });
        let used = local(|l| {
            l.opened.borrow_mut().push(Arc::clone(&self.core));
            remove_last(&mut l.took.borrow_mut(), &self.core)
        });
        // The call around it on a frame of this thread (point 2): this thread's calls use the
        // open world while the scope lasts.
        let over = held(&self.core).map(registered);
        let over = over.filter(|frame| frame.busy.get() && !frame.opened.replace(true));
        let _opening = Opening {
            core: &self.core,
            address,
            used: used == Some(true),
            over,
        };
        f()
    }

    /// Takes a world another thread opened and runs plugin code with now ([`away`]) for one
    /// call of this thread (module docs, point 6). `queued`: this thread's request, taken out
    /// of the queue with it; `None` when the request is out of the queue already (an owner
    /// lends the world to it).
    pub(super) fn take_open(&self, whole: bool, queued: Option<&Arc<Request>>) -> Option<Took> {
        // Pairs with the fence of `reopen`: either the holder sees this thread's request and
        // rings it, or this thread sees the open gate.
        fence(Ordering::SeqCst);
        let mut state = lock(&self.core.state);
        if state.closed || state.open.is_empty() {
            return None;
        }
        let queued_at = match queued {
            Some(request) => Some(state.queue.iter().position(|r| Arc::ptr_eq(r, request))?),
            None => None,
        };
        let me = bell::bell();
        let open = state.open.iter().rev().find(|o| {
            (o.whole || !whole)
                && !Arc::ptr_eq(&o.gate.holder, &me)
                && !o.gate.wanted.load(Ordering::Relaxed)
                && o.gate
                    .state
                    .compare_exchange(AWAY, TAKEN, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
        })?;
        let (world, lent_whole, event, gate) = (
            open.world.load(Ordering::Relaxed),
            open.whole,
            open.event,
            Arc::clone(&open.gate),
        );
        if let Some(at) = queued_at {
            state.queue.remove(at);
            if state.queue.is_empty() {
                self.core.pending.store(false, Ordering::Relaxed);
            }
        }
        drop(state);
        let took = self.took(world, lent_whole, gate, whole, false);
        took.request.event.store(event, Ordering::Relaxed);
        *lock(&took.gate.taker) = Some(Arc::clone(&took.request));
        if event {
            took.gate.used.store(true, Ordering::Relaxed);
        }
        Some(took)
    }
}

impl<L: Lend> Slot<L> {
    /// The world this thread opened, for one of its own calls while its gate is shut (in a
    /// host call, [`back`]): no other thread uses it then (module docs, point 6). `None` when
    /// this thread has not opened it, it is not whole where `whole` asks so, the thread runs
    /// plugin code with it open, or another thread's call uses it still (this thread runs a call
    /// handed to it inside its wait for that one).
    pub(super) fn own_open(&self, whole: bool) -> Option<Took> {
        let shut = local(|l| l.back.get() > 0 || !l.away.get()) == Some(true);
        if !shut {
            return None;
        }
        let me = bell::bell();
        let state = lock(&self.core.state);
        let open = state
            .open
            .iter()
            .rev()
            .find(|o| Arc::ptr_eq(&o.gate.holder, &me))
            .filter(|o| o.gate.is_shut())?;
        if whole && !open.own_whole {
            return None;
        }
        let (world, lent_whole, gate) = (
            open.world.load(Ordering::Relaxed),
            open.own_whole,
            Arc::clone(&open.gate),
        );
        drop(state);
        Some(self.took(world, lent_whole, gate, whole, true))
    }

    /// Whether this thread opened the world and may use it now ([`Slot::own_open`]), not
    /// holding it in a frame or using it already: a hold inside its host call holds it
    /// through such a call.
    pub fn opened_here(&self) -> bool {
        if held(&self.core).is_some_and(|frame| !registered(frame).opened.get())
            || local(|l| l.took.borrow().iter().any(|c| Arc::ptr_eq(c, &self.core))) != Some(false)
        {
            return false;
        }
        let me = bell::bell();
        lock(&self.core.state)
            .open
            .iter()
            .rev()
            .find(|o| Arc::ptr_eq(&o.gate.holder, &me))
            .is_some_and(|o| o.gate.is_shut())
    }

    /// Whether a call of this thread on the world ([`Slot::call`]) uses it at once: it holds it
    /// and lends it to nobody now, or opened it ([`Slot::opened_here`]).
    pub fn is_free_here(&self) -> bool {
        match held(&self.core).map(registered) {
            Some(frame) if !frame.opened.get() => !frame.busy.get() && !frame.generators,
            _ => self.opened_here(),
        }
    }

    /// A call of this thread on an open world at `world`, its lease in the call from the start;
    /// `own`: a world this thread opened itself ([`Slot::own_open`]).
    fn took(
        &self,
        world: *mut (),
        lent_whole: bool,
        gate: Arc<Gate>,
        whole: bool,
        own: bool,
    ) -> Took {
        local(|l| l.took.borrow_mut().push(Arc::clone(&self.core)));
        // The call runs as on a lent world (`run`), its lease in the call from the start.
        let request = self.request(whole);
        request.world.store(world, Ordering::Relaxed);
        request.lent_whole.store(lent_whole, Ordering::Relaxed);
        request
            .lease
            .store(lease_word(0, IN_CALL), Ordering::Relaxed);
        if !own {
            *lock(&request.lender) = Some(Arc::clone(&gate.holder));
        }
        Took {
            core: Arc::clone(&self.core),
            request,
            gate,
            own,
        }
    }
}

/// An open world this thread took for one call ([`Slot::take_open`]).
pub(super) struct Took {
    core: Arc<Core>,
    /// The call's lease, `IN_CALL`, with the world's address.
    request: Arc<Request>,
    gate: Arc<Gate>,
    /// A world this thread opened itself: its gate stays shut ([`Slot::own_open`]).
    own: bool,
}

impl Took {
    /// Runs `f` on the taken world, then gives it back, also on unwind.
    pub(super) fn run<L: Lend, R>(
        self,
        f: impl for<'x> FnOnce(&'x mut L::World<'x>, bool) -> R,
    ) -> R {
        let _back = GiveBack(&self);
        run::<L, R>(&self.request, f)
    }
}

/// Gives a taken open world back to its holder when the call ends (module docs, point 6).
struct GiveBack<'a>(&'a Took);

impl Drop for GiveBack<'_> {
    fn drop(&mut self) {
        let took = self.0;
        local(|l| {
            remove_last(&mut l.took.borrow_mut(), &took.core);
        });
        if took.own {
            return;
        }
        lock(&took.gate.taker).take();
        took.gate.state.store(AWAY, Ordering::Release);
        took.gate.holder.ring();
        // Another thread that waits for the world takes it now.
        if took.core.pending.load(Ordering::Relaxed) {
            ring_queued(&took.core);
        }
    }
}

/// Takes a world this thread opened ([`Slot::open`]) off its slot when the scope ends.
struct Opening<'a> {
    core: &'a Arc<Core>,
    address: *mut (),
    /// Whether a call of this thread around it uses the world (`Local::took`): not the one opened
    /// in it, which is free for this thread's calls until the scope ends.
    used: bool,
    /// The frame whose call opened it ([`Frame::opened`]).
    over: Option<&'a Frame>,
}

/// Takes the last `core` off `list`; whether it was there.
fn remove_last(list: &mut Vec<Arc<Core>>, core: &Arc<Core>) -> bool {
    let at = list.iter().rposition(|c| Arc::ptr_eq(c, core));
    at.map(|at| list.remove(at)).is_some()
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.core.state);
        let at = state
            .open
            .iter()
            .rposition(|o| o.world.load(Ordering::Relaxed) == self.address);
        let open = at.map(|at| state.open.remove(at));
        drop(state);
        // `away` shut the gate when it ended; off the slot, no thread takes the world again.
        if let Some(open) = open {
            shut(&open.gate);
        }
        if let Some(frame) = self.over {
            frame.opened.set(false);
        }
        local(|l| {
            remove_last(&mut l.opened.borrow_mut(), self.core);
            if self.used {
                l.took.borrow_mut().push(Arc::clone(self.core));
            }
        });
    }
}

/// Whether this thread is inside a host call of plugin code, or holds a world: what plugin code
/// opens there is the world of a step that is not over ([`Slot::open`]).
pub fn nested() -> bool {
    local(|l| l.away.get() || l.back.get() > 0 || !l.holds.borrow().is_empty()) == Some(true)
}

/// Plugin code inside a host call of other plugin code has a gate of its own (module docs,
/// point 6): the one around the host call stays shut until that call returns. The thread's own
/// state comes back when the inner scope ends, also on unwind.
struct Level(Option<(bool, u32, Option<Arc<Gate>>)>);

impl Level {
    fn enter() -> Level {
        Level(
            local(|l| {
                (l.away.get() || l.back.get() > 0).then(|| {
                    let gate = l.gate.borrow_mut().take();
                    (l.away.replace(false), l.back.replace(0), gate)
                })
            })
            .flatten(),
        )
    }
}

impl Drop for Level {
    fn drop(&mut self) {
        if let Some((away, back, gate)) = self.0.take() {
            local(|l| {
                l.away.set(away);
                l.back.set(back);
                *l.gate.borrow_mut() = gate;
            });
        }
    }
}

/// Runs `f`, plugin code, with the worlds this thread opened ([`Slot::open`]) open to the
/// threads that wait for them: they take them for their calls while `f` runs outside host
/// calls, and each host call takes them back first ([`back`]). Only `f()` when this thread
/// has none open, or inside a host call or another `away`.
pub fn away<R>(f: impl FnOnce() -> R) -> R {
    let _code = Handler::enter();
    let gate = local(|l| {
        if l.away.get() || l.back.get() > 0 || l.opened.borrow().is_empty() {
            return None;
        }
        let gate = l.gate.borrow().clone()?;
        l.away.set(true);
        Some(gate)
    })
    .flatten();
    let Some(gate) = gate else {
        return f();
    };
    let away = Away(gate);
    local(|l| reopen(&away.0, l));
    f()
}

/// Shuts the gate when plugin code with open worlds ends, also on unwind.
struct Away(Arc<Gate>);

impl Drop for Away {
    fn drop(&mut self) {
        shut(&self.0);
        local(|l| l.away.set(false));
    }
}

/// Takes the worlds this thread opened back for a host call ([`away`]): until the guard drops
/// they are this thread's alone, waiting for a thread that uses one now; then they are open
/// again. A thread with none open only counts its host calls.
pub fn back() -> Back {
    // Every host call passes here: the gate is used in place, and only a wait keeps a handle.
    let handler = Handler::pause();
    let (shuts, taken) = local(|l| {
        let depth = l.back.get();
        l.back.set(depth + 1);
        if depth > 0 || !l.away.get() {
            return (false, None);
        }
        let gate = l.gate.borrow();
        let taken = gate.as_ref().filter(|gate| !try_shut(gate));
        (gate.is_some(), taken.map(Arc::clone))
    })
    .unwrap_or_default();
    if let Some(gate) = taken {
        shut(&gate);
    }
    let was_taken = shuts
        && local(|l| {
            let gate = l.gate.borrow();
            gate.as_ref().is_some_and(|g| {
                g.used.load(Ordering::Relaxed) && g.used.swap(false, Ordering::Relaxed)
            })
        }) == Some(true);
    Back {
        shuts,
        was_taken,
        _handler: handler,
        thread: PhantomData,
    }
}

/// A host call of this thread ([`back`]); it stays on the thread.
#[derive(Debug)]
#[must_use = "the worlds are back only while the guard lives"]
pub struct Back {
    /// Whether this host call shut the thread's gate and opens it again.
    shuts: bool,
    was_taken: bool,
    /// Dropped after the gate is open again.
    _handler: Handler,
    thread: PhantomData<*const ()>,
}

impl Back {
    /// Whether another thread used the event's world this thread runs a handler with since its
    /// last host call: what that thread wrote waits in the world's queue.
    pub fn was_taken(&self) -> bool {
        self.was_taken
    }
}

impl Drop for Back {
    fn drop(&mut self) {
        local(|l| {
            l.back.set(l.back.get().saturating_sub(1));
            if self.shuts
                && let Some(gate) = l.gate.borrow().as_ref()
            {
                reopen(gate, l);
            }
        });
    }
}

/// Takes every world this thread opened off its slot for the rest of its scope, in a host
/// call ([`back`]) that is about to move or drop worlds it holds (it loads or unloads one):
/// no thread takes them from then on (module docs, point 6).
pub fn withdraw() {
    local(|l| {
        debug_assert!(
            !l.away.get() || l.back.get() > 0,
            "withdraw outside a host call"
        );
        let me = bell::bell();
        for core in l.opened.borrow().iter() {
            lock(&core.state)
                .open
                .retain(|o| !Arc::ptr_eq(&o.gate.holder, &me));
        }
    });
}

/// Opens the gate of this thread's open worlds and rings the threads that wait for them; `l`
/// is this thread's state.
fn reopen(gate: &Gate, l: &Local) {
    gate.state.store(AWAY, Ordering::Release);
    // Pairs with the fence of `take_open`: either this thread sees a request posted meanwhile
    // and rings its caller, or that caller sees the open gate.
    fence(Ordering::SeqCst);
    for core in l.opened.borrow().iter() {
        if core.pending.load(Ordering::Relaxed) {
            ring_queued(core);
        }
    }
}

/// Shuts the gate of this thread's open worlds unless a thread uses one now.
fn try_shut(gate: &Gate) -> bool {
    matches!(
        gate.state
            .compare_exchange(AWAY, SHUT, Ordering::Acquire, Ordering::Relaxed),
        Ok(_) | Err(SHUT)
    )
}

/// Shuts the gate of this thread's open worlds, after the thread that uses one gave it back.
fn shut(gate: &Arc<Gate>) {
    if try_shut(gate) {
        return;
    }
    gate.wanted.store(true, Ordering::Relaxed);
    // The call that uses the world may wait for a lock this thread holds: the wait chains lead
    // from here to it, so that wait hands its own call to this one (module docs, help).
    let taker = Target::Taken(Arc::clone(gate));
    bell::wait_for(Wait::Lent, Some(taker), None, || {
        if try_shut(gate) {
            Check::Done(())
        } else {
            Check::Sleep(crate::REPORT_AFTER)
        }
    });
    // A thread that found it wanted waits for the ring of `reopen`.
    gate.wanted.store(false, Ordering::Relaxed);
}

/// Rings the callers that wait for the world of `core`.
fn ring_queued(core: &Core) {
    for request in &lock(&core.state).queue {
        request.caller.ring();
    }
}
