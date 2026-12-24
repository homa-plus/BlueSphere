//! The locks of a plugin that hosts plugins (`soulshale.hosting` 1.4 `wait_lock`): the plugin
//! takes a free lock itself, and waits for a held one here, as the host waits for the lock of a
//! serialized plugin ([`crate::serial_lock`]). So its wait lends the world of the callback, the
//! host knows whom it waits for, and no cycle of waits hangs.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

use soulshale_abi::hosting::{HostedLock, lock_wait};
use soulshale_handover::{
    LockWait, ThreadToken, Wait, Waker, offer_help, owner_wait_for, owner_wait_or_help,
    owner_wait_or_refuse, thread_token, waker,
};

use crate::api::{Error, Result};
use crate::context::Held as _;
use crate::events::bus::{CallState, with_call_state};
use crate::lockcheck::{self, CheckedMutex};
use crate::{Plugin, context, crash};

/// The waiting threads, each with the address of its lock's holder.
static WAITING: CheckedMutex<Vec<(usize, Waker)>> =
    CheckedMutex::new("hosted lock waits", Vec::new());

/// Wakes the threads waiting for the lock whose holder is at `lock`.
pub(crate) fn wake(lock: usize) {
    let waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    for (_, waker) in waiting.iter().filter(|(at, _)| *at == lock) {
        waker.wake();
    }
}

/// This thread in [`WAITING`], from before its first try to take the lock: a release it misses
/// comes before that try, which then takes the lock.
struct Waiting(usize, ThreadToken);

impl Waiting {
    fn new(lock: usize) -> Waiting {
        let waker = waker();
        let token = waker.token();
        WAITING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((lock, waker));
        Waiting(lock, token)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let me = |(lock, waker): &(usize, Waker)| *lock == self.0 && waker.token() == self.1;
        if let Some(at) = waiting.iter().rposition(me) {
            waiting.swap_remove(at);
        }
    }
}

/// What a wait for the holder it began with ended with.
enum Ended {
    Taken,
    /// Another thread holds the lock now: the wait starts anew.
    Moved,
    /// The holder waits for this thread: it gets the call.
    Help(Waker),
    Refused,
}

/// `wait_lock`: waits for `lock`, which `plugin` found held; one of [`lock_wait`].
///
/// # Safety
/// The record is valid as [`HostedLock`] says, until the call returns.
pub(crate) unsafe fn wait(plugin: &Plugin, lock: &HostedLock) -> Result<u32> {
    if usize::try_from(lock.size).unwrap_or(0) < size_of::<HostedLock>() {
        return Err(Error::invalid("the lock record is too small"));
    }
    if lock.holder.is_null() || !lock.holder.is_aligned() {
        return Err(Error::invalid("a lock without its holder"));
    }
    // SAFETY: an aligned place of the plugin, valid for the call and used only atomically.
    let holder = unsafe { &*lock.holder.cast::<AtomicU64>() };
    // SAFETY: the plugin's function with its data.
    let try_lock = || unsafe { (lock.try_lock)(lock.user) } != 0;
    if crate::no_wait::active() {
        return Ok(if try_lock() {
            lock_wait::TAKEN
        } else {
            lock_wait::REFUSED
        });
    }
    // The worlds this thread opened stay its own: the holder may use the callback's.
    let _back = soulshale_handover::back();
    let _waiting = Waiting::new(lock.holder.addr());
    let (world, tag, handed) = {
        // SAFETY: null or the context of the running callback.
        match unsafe { context::ctx(lock.ctx) } {
            // A callback with every world lends them whole, so the holder never needs its call.
            Some(ctx) => {
                let world = ctx.world.as_deref().map(crate::api::Owned::handle);
                (world, ctx.plugin.tag, ctx.worlds.is_none())
            }
            // The context of a thread is of no use on another one.
            None => (None, plugin.tag, lock.ctx.is_null()),
        }
    };
    let call = lock.call.filter(|_| handed);
    let mut nests = call.is_some();
    loop {
        let at = holder.load(Ordering::SeqCst);
        let ready = || {
            if try_lock() {
                Some(Ended::Taken)
            } else {
                (holder.load(Ordering::SeqCst) != at).then_some(Ended::Moved)
            }
        };
        let mut ended = Ended::Moved;
        let mut wait = || {
            ended = match crash::waker_of(at) {
                Some(by) if nests => match owner_wait_or_help(Wait::PluginLock, &by, ready) {
                    LockWait::Ready(ended) => ended,
                    LockWait::Help => Ended::Help(by),
                },
                Some(by) => {
                    owner_wait_or_refuse(Wait::PluginLock, &by, ready).unwrap_or(Ended::Refused)
                }
                None => owner_wait_for(Wait::PluginLock, ThreadToken::from_raw(at), ready),
            };
        };
        // SAFETY: as above. It ends before the holder may get the context.
        match unsafe { context::ctx(lock.ctx) } {
            Some(mut ctx) => (&mut *ctx).hold(&mut wait),
            None => wait(),
        }
        let by = match ended {
            Ended::Taken => return Ok(lock_wait::TAKEN),
            Ended::Refused => return Ok(lock_wait::REFUSED),
            Ended::Moved => {
                nests = call.is_some();
                continue;
            }
            Ended::Help(by) => by,
        };
        let state = CallState::current();
        let mut after = None;
        let mut run = || {
            if holder.load(Ordering::SeqCst) != thread_token().get() {
                return false;
            }
            nests = false;
            lockcheck::assert_free(&tag.id, "a call handed to a lock's holder");
            let (Some(call), Ok(_entered)) = (call, crash::enter(tag, true)) else {
                return false;
            };
            let (ran, left) = with_call_state(state, || {
                context::live_here(lock.ctx, world, || {
                    // SAFETY: the plugin's function with its data; this thread holds the lock,
                    // and the waiting one uses neither its data nor its context meanwhile.
                    let ran = unsafe { call(lock.user) };
                    ran != 0
                })
            });
            after = ran.then_some(left);
            ran
        };
        let helped = offer_help(&by, ready, &mut run);
        if helped.ran {
            if let Some(left) = after {
                left.resume();
            }
            return Ok(lock_wait::RAN);
        }
        if let Some(Ended::Taken) = helped.ready {
            return Ok(lock_wait::TAKEN);
        }
    }
}

#[cfg(test)]
#[path = "hosted_lock_tests.rs"]
mod tests;
