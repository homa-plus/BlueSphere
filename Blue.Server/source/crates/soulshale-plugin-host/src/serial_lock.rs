//! The re-entrant lock of a serialized plugin, whose wait never closes a cycle.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use std::sync::{Mutex, MutexGuard, PoisonError};

use soulshale_handover::{
    LockWait, ThreadToken, Wait, Waker, offer_help, owner_wait_for, owner_wait_or_help,
    owner_wait_or_refuse, waker,
};

/// A token of the current thread, never 0 and unique among threads (for [`SerialLock`]).
fn thread_token() -> u64 {
    soulshale_handover::thread_token().get()
}

/// The lock of a serialized plugin, re-entrant for the thread holding it (nested calls).
///
/// A thread that waits for the lock waits as a world owner
/// ([`soulshale_handover::owner_wait_or_help`] the holder): it lends what the call holds
/// ([`crate::context::Held`]), so a holder that waits for that world goes on. When the holder
/// waits for this thread and it cannot serve the holder (plugin A on one thread calls into B
/// while B on another thread calls into A), the call is handed to the holder ([`Lock::Help`]),
/// which runs it nested in its own call, as Paper nests events in a call. The unlock wakes the
/// waiters.
///
/// A call that cannot run on the holder may be refused instead ([`SerialLock::lock_or_refuse`]).
/// The refused thread often comes back at once with its next call, before a waiter it made way
/// for runs: the same cycle closes again, and every call of both would end refused. So the
/// unlock hands the lock over to such a waiter ([`Waiters::next`]).
#[derive(Debug, Default)]
pub(crate) struct SerialLock {
    /// [`thread_token`] of the holding thread, 0 when free: a thread takes the lock by storing
    /// its token, or gets it stored by the thread that hands it over.
    holder: AtomicU64,
    /// Whether threads may wait: the unlock then wakes them.
    contended: AtomicBool,
    waiters: Mutex<Waiters>,
}

/// The threads waiting for a [`SerialLock`].
#[derive(Debug, Default)]
struct Waiters {
    /// Those the next unlock wakes.
    asleep: Vec<Waker>,
    /// Those in [`SerialLock::lock_or_refuse`], in the order they came: the lock is handed to
    /// the first one.
    next: Vec<Waker>,
}

/// A held [`SerialLock`].
pub(crate) struct SerialGuard<'a> {
    lock: &'a SerialLock,
    got: Got,
}

/// How a call got the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Got {
    /// Its thread held it: a nested call.
    Nested,
    /// It was free.
    Free,
    /// The last holder handed it over. Its unlock hands it on to nobody, so waiters for functions
    /// do not pass it around among themselves while event handlers wait.
    Handed,
}

/// What [`SerialLock::lock`] got.
pub(crate) enum Lock<'a> {
    /// The lock.
    Held(SerialGuard<'a>),
    /// The holder waits for this thread: hand the call to it ([`SerialLock::help`]).
    Help(Waker),
}

#[cfg(test)]
impl Lock<'_> {
    /// Whether it got the lock.
    pub(crate) fn is_some(&self) -> bool {
        matches!(self, Lock::Held(_))
    }
}

/// What [`SerialLock::help`] ended with.
pub(crate) enum Helped<'a> {
    /// The holder ran the call.
    Ran,
    /// The lock came free first: the call runs here.
    Held(SerialGuard<'a>),
    /// The holder no longer held the lock when it took the call: wait again.
    Again,
}

impl SerialLock {
    /// Locks it for this thread. A wait lends what `held` has.
    pub(crate) fn lock(&self, held: &mut impl crate::context::Held) -> Lock<'_> {
        if let Some(guard) = self.lock_now() {
            return Lock::Held(guard);
        }
        let mut waited = None;
        held.hold(&mut || waited = Some(self.wait()));
        match waited.unwrap_or_else(|| self.wait()) {
            Waited::Locked(guard) => Lock::Held(guard),
            Waited::Help(holder) => Lock::Help(holder),
        }
    }

    /// [`SerialLock::lock`] for a call that cannot run on the holder: `None` when the lock never
    /// comes free while this thread waits, because its holder waits for this thread, directly
    /// or through other threads, and this thread's call is the one of the cycle to be refused.
    /// Also when another thread holds it and this one must not wait ([`crate::no_wait`]).
    pub(crate) fn lock_or_refuse(
        &self,
        held: &mut impl crate::context::Held,
    ) -> Option<SerialGuard<'_>> {
        if let Some(guard) = self.lock_now() {
            return Some(guard);
        }
        if crate::no_wait::active() {
            return None;
        }
        let mut waited = None;
        held.hold(&mut || waited = self.wait_or_refuse());
        waited
    }

    /// Locks it if this thread holds it already or it is free.
    pub(crate) fn lock_now(&self) -> Option<SerialGuard<'_>> {
        let me = thread_token();
        // Only this thread takes the lock for itself, and one that is handed to it stays its
        // own until it unlocks, so equality cannot race.
        let got = match self.take(me) {
            Ok(()) => Got::Free,
            Err(holder) if holder == me => Got::Nested,
            Err(_) => return None,
        };
        Some(SerialGuard { lock: self, got })
    }

    /// Takes the lock for the thread `me` if it is free; `Err` with its holder otherwise.
    fn take(&self, me: u64) -> Result<(), u64> {
        self.holder
            .compare_exchange(0, me, Ordering::Acquire, Ordering::Acquire)
            .map(drop)
    }

    fn waiters(&self) -> MutexGuard<'_, Waiters> {
        self.waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Blocks until this thread has the lock; `None` as [`SerialLock::lock_or_refuse`] says.
    fn wait_or_refuse(&self) -> Option<SerialGuard<'_>> {
        let next = Next::new(self);
        loop {
            let holder = self.holder.load(Ordering::Acquire);
            let ready = || self.try_take(holder);
            let tried = match crate::crash::waker_of(holder) {
                Some(by) => owner_wait_or_refuse(Wait::PluginLock, &by, ready),
                None => Some(owner_wait_for(
                    Wait::PluginLock,
                    ThreadToken::from_raw(holder),
                    ready,
                )),
            };
            match tried {
                Some(Try::Got(guard)) => return Some(guard),
                Some(Try::Moved) => {}
                // It may have been handed to this thread at the last moment.
                None => return next.end(),
            }
        }
    }

    /// Whether this thread holds the lock (the holder a waiter handed its call to).
    pub(crate) fn held_here(&self) -> bool {
        self.holder.load(Ordering::Acquire) == thread_token()
    }

    /// Hands the call `run` to `holder` after [`Lock::Help`] ([`soulshale_handover::offer_help`]).
    pub(crate) fn help(&self, holder: &Waker, run: &mut dyn FnMut() -> bool) -> Helped<'_> {
        let held = holder.token().get();
        // A new holder ends the offer too: the wait starts anew for it.
        let helped = offer_help(holder, || self.try_take(held), run);
        let guard = match helped.ready {
            Some(Try::Got(guard)) => Some(guard),
            Some(Try::Moved) | None => None,
        };
        match (helped.ran, guard) {
            // Released at once (waking the waiters): the call ran on the holder.
            (true, _) => Helped::Ran,
            (false, Some(guard)) => Helped::Held(guard),
            (false, None) => Helped::Again,
        }
    }

    /// Blocks until the lock is free or the holder waits for this thread ([`Waited::Help`]).
    fn wait(&self) -> Waited<'_> {
        loop {
            // A new holder starts the wait anew.
            let holder = self.holder.load(Ordering::Acquire);
            let locked = match crate::crash::waker_of(holder) {
                Some(helper) => {
                    match owner_wait_or_help(Wait::PluginLock, &helper, || self.try_take(holder)) {
                        LockWait::Ready(locked) => locked,
                        LockWait::Help => return Waited::Help(helper),
                    }
                }
                // The wait declines the holder's requests it cannot serve.
                None => owner_wait_for(Wait::PluginLock, ThreadToken::from_raw(holder), || {
                    self.try_take(holder)
                }),
            };
            if let Try::Got(guard) = locked {
                return Waited::Locked(guard);
            }
        }
    }

    /// Takes the lock if it is free or was handed to this thread; `None` while `holder` holds it
    /// (this thread's waker is then woken by the unlock).
    fn try_take(&self, holder: u64) -> Option<Try<'_>> {
        let me = thread_token();
        let mut waiters = self.waiters();
        // Dekker with the unlock: either this try sees it free, or the unlock sees
        // `contended` and wakes the waker pushed before it takes `waiters`.
        self.contended.store(true, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        let got = match self.take(me) {
            Ok(()) => Got::Free,
            Err(now) if now == me => Got::Handed,
            Err(now) if now != holder => return Some(Try::Moved),
            Err(_) => {
                waiters.asleep.push(waker());
                return None;
            }
        };
        Some(Try::Got(SerialGuard { lock: self, got }))
    }

    /// Unlocks it: hands it to the first of [`Waiters::next`] if it may (`hands`), and wakes the
    /// waiters.
    fn unlock(&self, hands: bool) {
        // A waiter that comes after this look is only woken below.
        if hands && self.contended.load(Ordering::Acquire) {
            let mut waiters = self.waiters();
            if let Some(next) = waiters.next.first() {
                self.holder.store(next.token().get(), Ordering::Release);
                next.wake();
                self.wake(&mut waiters);
                return;
            }
        }
        self.holder.store(0, Ordering::Release);
        fence(Ordering::SeqCst);
        if self.contended.load(Ordering::SeqCst) {
            self.wake(&mut self.waiters());
        }
    }

    /// Wakes every waiter; those that go on waiting say so again.
    fn wake(&self, waiters: &mut Waiters) {
        self.contended
            .store(!waiters.next.is_empty(), Ordering::SeqCst);
        for waiter in waiters.asleep.drain(..) {
            waiter.wake();
        }
    }
}

/// This thread among the waiters the lock is handed to ([`Waiters::next`]) until dropped.
struct Next<'a>(&'a SerialLock);

impl<'a> Next<'a> {
    fn new(lock: &'a SerialLock) -> Next<'a> {
        lock.waiters().next.push(waker());
        Next(lock)
    }

    /// Ends a wait that was refused: the lock, if it was handed to this thread meanwhile.
    fn end(self) -> Option<SerialGuard<'a>> {
        let lock = self.0;
        drop(self);
        // Nobody hands it over any more.
        (lock.holder.load(Ordering::Acquire) == thread_token()).then_some(SerialGuard {
            lock,
            got: Got::Handed,
        })
    }
}

impl Drop for Next<'_> {
    fn drop(&mut self) {
        let me = thread_token();
        let mut waiters = self.0.waiters();
        // The last one: a wait nested in another one's serving ends first.
        if let Some(at) = waiters.next.iter().rposition(|w| w.token().get() == me) {
            waiters.next.remove(at);
        }
    }
}

/// A try of [`SerialLock::try_take`] that did not find `holder` holding the lock.
enum Try<'a> {
    /// This thread has the lock now.
    Got(SerialGuard<'a>),
    /// Another thread holds it now: the wait starts anew.
    Moved,
}

/// What [`SerialLock::wait`] ended with.
enum Waited<'a> {
    Locked(SerialGuard<'a>),
    Help(Waker),
}

impl Drop for SerialGuard<'_> {
    fn drop(&mut self) {
        if self.got != Got::Nested {
            self.lock.unlock(self.got == Got::Free);
        }
    }
}
