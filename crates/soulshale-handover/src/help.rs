//! Calls a lock waiter hands to the lock's holder (module docs of `lend`, help).

use std::cell::Cell;
use std::rc::Rc;

use super::{Core, Frame, Request, WAITING, bell, local, registered};
use crate::Wait;
use crate::bell::{Check, Doorbell, Target};
use crate::sync::{Arc, AtomicU8, Ordering, lock};

/// [`Help::state`]: offered, not taken yet.
const OFFERED: u8 = 0;
/// The holder runs the call.
const RUNNING: u8 = 1;
/// The holder ran it.
const RAN: u8 = 2;
/// The holder took it but no longer holds the lock: it did not run.
const NOT_RUN: u8 = 3;
/// The waiter took it back (the lock came free first).
const WITHDRAWN: u8 = 4;

/// A lock waiter's call handed to the lock's holder (module docs, help).
#[derive(Debug)]
pub(crate) struct Help {
    state: AtomicU8,
    /// The address of the waiter's `&mut dyn FnMut() -> bool` (module docs, point 5).
    run: *mut (),
    asker: Arc<Doorbell>,
    /// The waiter's free frames, outermost first.
    frames: Vec<*const Frame>,
    /// The worlds the waiter owns outside of holds.
    owned: Vec<Arc<Core>>,
}

// SAFETY: the addresses are used only by the thread that took the help, between its CAS to
// RUNNING and its store of the end, while the waiter keeps them alive and unused (module
// docs, point 5).
unsafe impl Send for Help {}
// SAFETY: as for `Send`; the other fields are shared state.
unsafe impl Sync for Help {}

/// Whether this thread, waiting for the lock of the thread of `helper`, should hand its call to
/// it: `helper` waits for this thread to go on (it lent this thread the world its call uses, or
/// waits for a lock this thread holds), or for a world this thread holds or owns and does not
/// lend it.
pub(crate) fn needs_help(helper: &Arc<Doorbell>) -> bool {
    match bell::way_to(helper, bell::bell().rank).map(|way| way.last) {
        None => false,
        Some(bell::Hop::Thread) => true,
        Some(bell::Hop::World) => requested(),
    }
}

/// Whether requests wait for worlds this thread holds or owns.
fn requested() -> bool {
    local(|l| {
        let holds = l.holds.borrow();
        holds
            .iter()
            .any(|&frame| registered(frame).core.pending.load(Ordering::Relaxed))
            || l.owned
                .borrow()
                .iter()
                .any(|core| core.pending.load(Ordering::Relaxed))
    })
    .unwrap_or(false)
}

/// [`crate::offer_help`]: hands `run` to `helper` and waits without serving until it ran, did
/// not run, or `ready` gave a value before it was taken.
pub(crate) fn offer<R>(
    helper: &Arc<Doorbell>,
    mut ready: impl FnMut() -> Option<R>,
    run: &mut dyn FnMut() -> bool,
) -> crate::Helped<R> {
    let me = bell::bell();
    let mut run = run;
    let handing = Handing::new((&raw mut run).cast(), me);
    let help = &handing.0.help;
    lock(&helper.helps).push(Arc::clone(help));
    helper.asked.store(true, Ordering::Release);
    helper.ring();
    let mut got = None;
    let watch = bell::Watch::new(
        Wait::Lent,
        Some(Target::Thread(Arc::clone(helper))),
        None,
        Some(Arc::clone(helper)),
    );
    let ran = bell::wait_quiet(watch, &handing.0, || {
        match help.state.load(Ordering::Acquire) {
            RAN => Check::Done(true),
            NOT_RUN | WITHDRAWN => Check::Done(false),
            OFFERED => {
                if got.is_none() {
                    got = ready();
                }
                if got.is_some()
                    && help
                        .state
                        .compare_exchange(OFFERED, WITHDRAWN, Ordering::Acquire, Ordering::Relaxed)
                        .is_ok()
                {
                    return Check::Done(false);
                }
                Check::Sleep(crate::REPORT_AFTER)
            }
            _ => Check::Sleep(crate::REPORT_AFTER),
        }
    });
    lock(&helper.helps).retain(|h| !Arc::ptr_eq(h, help));
    drop(handing);
    crate::Helped { ran, ready: got }
}

/// A call this thread handed to another one, with the frames and owned worlds that are off this
/// thread's lists meanwhile (module docs, point 5).
pub(crate) struct Handed {
    help: Arc<Help>,
    /// This thread's holds before.
    holds: Vec<*const Frame>,
    /// Whether the worlds are back.
    back: Cell<bool>,
}

impl Handed {
    /// Takes the call back if the other thread did not take it yet.
    fn withdraw(&self) {
        let state = &self.help.state;
        let _ = state.compare_exchange(OFFERED, WITHDRAWN, Ordering::Acquire, Ordering::Relaxed);
        if self.ended() {
            self.take_back();
        }
    }

    /// Whether the other thread is done with the worlds or never gets them.
    fn ended(&self) -> bool {
        !matches!(self.help.state.load(Ordering::Acquire), OFFERED | RUNNING)
    }

    /// Puts the worlds back on this thread's lists, where they were: below those of a call
    /// this thread runs meanwhile.
    fn take_back(&self) {
        if self.back.replace(true) {
            return;
        }
        local(|l| {
            let mut holds = l.holds.borrow_mut();
            for (i, frame) in self.holds.iter().enumerate() {
                if self.help.frames.contains(frame) {
                    let mut below = self.holds[..i].iter().rev();
                    let at = below
                        .find_map(|b| holds.iter().position(|h| h == b))
                        .map_or(0, |at| at + 1);
                    holds.insert(at, *frame);
                }
            }
            l.owned
                .borrow_mut()
                .splice(0..0, self.help.owned.iter().cloned());
        });
    }
}

/// [`Handed`] while this thread waits for it.
struct Handing(Rc<Handed>);

impl Handing {
    fn new(run: *mut (), me: Arc<Doorbell>) -> Handing {
        let holds = local(|l| l.holds.borrow().clone()).unwrap_or_default();
        let (frames, kept): (Vec<_>, Vec<_>) = holds
            .iter()
            .copied()
            .partition(|&frame| !registered(frame).busy.get());
        let owned = local(|l| {
            *l.holds.borrow_mut() = kept;
            std::mem::take(&mut *l.owned.borrow_mut())
        });
        let handed = Rc::new(Handed {
            help: Arc::new(Help {
                state: AtomicU8::new(OFFERED),
                run,
                asker: me,
                frames,
                owned: owned.unwrap_or_default(),
            }),
            holds,
            back: Cell::new(false),
        });
        local(|l| l.handed.borrow_mut().push(Rc::clone(&handed)));
        Handing(handed)
    }
}

impl Drop for Handing {
    fn drop(&mut self) {
        self.0.take_back();
        local(|l| l.handed.borrow_mut().retain(|h| !Rc::ptr_eq(h, &self.0)));
    }
}

/// Takes back the worlds of the calls this thread handed over that ended, while it is still in
/// a call another thread handed to it; whether there were any.
pub(crate) fn reclaim() -> bool {
    local(|l| {
        let mut any = false;
        for handed in l.handed.borrow().iter() {
            if !handed.back.get() && handed.ended() {
                handed.take_back();
                any = true;
            }
        }
        any
    })
    .unwrap_or(false)
}

/// Runs the calls lock waiters handed to this thread (`me`); whether it ran any. `own`: the call
/// this thread waits for itself.
pub(crate) fn run_helps(me: &Arc<Doorbell>, own: Option<&Handed>) -> bool {
    if !me.asked.load(Ordering::Relaxed) || !me.asked.swap(false, Ordering::Acquire) {
        return false;
    }
    let _covered = Covered::new();
    let mut ran = false;
    // One at a time: a call may need a world handed over with the next one, which only a wait
    // inside this call can run then.
    while let Some(help) = next_help(me) {
        if help
            .state
            .compare_exchange(OFFERED, RUNNING, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            continue;
        }
        let end = HelpEnd(&help, Cell::new(RAN));
        if let Some(own) = own {
            own.withdraw();
        }
        {
            let _taken = Taken::new(&help, me);
            // SAFETY: the waiter's closure, alive and unused until the end below (module docs,
            // point 5).
            let run = unsafe { &mut **help.run.cast::<&mut dyn FnMut() -> bool>() };
            if !run() {
                end.1.set(NOT_RUN);
            }
        }
        drop(end);
        ran = true;
    }
    ran
}

/// Takes the first call handed to this thread off its list, which stays asked for the others.
fn next_help(me: &Doorbell) -> Option<Arc<Help>> {
    let mut helps = lock(&me.helps);
    let next = (!helps.is_empty()).then(|| helps.remove(0));
    me.asked.store(!helps.is_empty(), Ordering::Release);
    next
}

/// The request this thread waits for while it runs a call handed to it: it cannot take the world
/// before that call ends (module docs, liveness).
struct Covered(Option<Arc<Request>>);

impl Covered {
    fn new() -> Covered {
        let request = local(|l| l.waiting.borrow().clone())
            .flatten()
            // Covered further up the stack already.
            .filter(|r| !r.covered.swap(true, Ordering::AcqRel));
        // An offer made before: its lender looks again. One made after this sees the flag, since
        // the lender names itself under the same lock before it looks.
        if let Some(lender) = request.as_ref().and_then(|r| r.lender()) {
            lender.ring();
        }
        Covered(request)
    }
}

impl Drop for Covered {
    fn drop(&mut self) {
        let Some(request) = &self.0 else {
            return;
        };
        request.covered.store(false, Ordering::Release);
        if request.phase.load(Ordering::Acquire) == WAITING {
            // Whoever passed over it looks again.
            Core::wake(lock(&request.core.state), true);
        }
    }
}

/// Ends a help that ran, also by a panic (then as run: it may have done part of it).
struct HelpEnd<'a>(&'a Help, Cell<u8>);

impl Drop for HelpEnd<'_> {
    fn drop(&mut self) {
        self.0.state.store(self.1.get(), Ordering::Release);
        self.0.asker.ring();
    }
}

/// The waiter's frames and owned worlds on this thread while it runs the waiter's call: its
/// waits lend them and decline for them as the waiter would.
struct Taken<'a> {
    help: &'a Help,
    me: &'a Arc<Doorbell>,
}

impl<'a> Taken<'a> {
    fn new(help: &'a Help, me: &'a Arc<Doorbell>) -> Taken<'a> {
        me.helping.fetch_add(1, Ordering::Relaxed);
        for &frame in &help.frames {
            registered(frame).enter(me);
            local(|l| l.holds.borrow_mut().push(frame));
        }
        for core in &help.owned {
            lock(&core.state).owners.push(Arc::clone(me));
            local(|l| l.owned.borrow_mut().push(Arc::clone(core)));
        }
        Taken { help, me }
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        for core in &self.help.owned {
            let mut state = lock(&core.state);
            if let Some(at) = state.owners.iter().rposition(|b| Arc::ptr_eq(b, self.me)) {
                state.owners.remove(at);
            }
            drop(state);
            local(|l| {
                let mut owned = l.owned.borrow_mut();
                if let Some(at) = owned.iter().rposition(|c| Arc::ptr_eq(c, core)) {
                    owned.remove(at);
                }
            });
        }
        for &frame in self.help.frames.iter().rev() {
            let held = registered(frame);
            held.leave(&mut lock(&held.core.state), self.me);
            local(|l| {
                let mut holds = l.holds.borrow_mut();
                if let Some(at) = holds.iter().rposition(|&f| std::ptr::eq(f, frame)) {
                    holds.remove(at);
                }
            });
        }
        self.me.helping.fetch_sub(1, Ordering::Relaxed);
    }
}
