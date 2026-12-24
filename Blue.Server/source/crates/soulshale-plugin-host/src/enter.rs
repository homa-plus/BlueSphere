//! A call into a plugin ([`Plugin::enter`]): its crash slot, its serialized lock or the
//! hand-over of the call to the lock's holder, and its timing.

use std::cell::Cell;
use std::sync::atomic::Ordering;

use soulshale_abi::{Status, status};

use crate::serial_lock::{self, SerialLock};
use crate::{Inner, Plugin, context, crash, events, lockcheck, no_wait};

/// Why a function another plugin called did not run ([`Plugin::enter_function`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotRun {
    /// The plugin is in a call that waits for this one, its lock's holder waits for this
    /// thread, or it has a holder and this thread must not wait ([`no_wait`]).
    Busy,
    /// [`soulshale_abi::limits::MAX_CALL_DEPTH`] calls are nested already.
    TooDeep,
    /// The plugin takes no calls any more.
    Stopped,
}

impl Plugin {
    /// A call that runs also while the plugin is disabled.
    pub(crate) fn enter_always(
        &self,
        what: &str,
        event: Option<(u32, bool)>,
        f: impl FnOnce() -> Status,
    ) -> Status {
        self.enter_if(|_| true, what, event, true, (), |()| f())
    }

    /// A call that runs only while the plugin takes calls.
    pub(crate) fn enter<H: context::Held>(
        &self,
        what: &str,
        event: Option<(u32, bool)>,
        locked: bool,
        held: H,
        f: impl FnOnce(H) -> Status,
    ) -> Status {
        self.enter_if(Plugin::takes_calls, what, event, locked, held, f)
    }

    /// `may_run` is asked right before the plugin runs, when the thread is known to be in it
    /// and has its lock: a plugin that was stopped while the call waited gets no call.
    fn enter_if<H: context::Held>(
        &self,
        may_run: fn(&Plugin) -> bool,
        what: &str,
        event: Option<(u32, bool)>,
        locked: bool,
        held: H,
        f: impl FnOnce(H) -> Status,
    ) -> Status {
        let f = |held| {
            if may_run(self) {
                f(held)
            } else {
                status::DISABLED
            }
        };
        lockcheck::assert_free(self.id(), what);
        let nested = event.is_some_and(|(_, n)| n);
        let _entered = match crash::enter(self.tag, nested) {
            Ok(entered) => entered,
            Err(refused) => return self.refuse(refused, what, event),
        };
        let mut call = Some((held, f));
        let _lock = match self.serialized.as_ref().filter(|_| locked) {
            Some(serial) => match self.lock_or_help(serial, what, event, &mut call) {
                Ok(guard) => Some(guard),
                Err(status) => return status,
            },
            None => None,
        };
        let Some((held, f)) = call.take() else {
            return status::PANICKED;
        };
        let result = self.run(held, f);
        self.panicked(result, what, event)
    }

    /// Runs `f`, a function of the plugin another plugin calls (`soulshale.interop`); its
    /// status. Unlike an event the call is never dropped or left waiting in a cycle of waits:
    /// the caller learns that it did not run. `nested`: it may run inside a call of the plugin
    /// on this thread or on the one holding its lock; `locked`: it needs the lock of a
    /// serialized plugin. What becomes of a function that panicked its caller decides
    /// ([`Plugin::function_panicked`]).
    pub(crate) fn enter_function<H: context::Held>(
        &self,
        nested: bool,
        locked: bool,
        mut held: H,
        f: impl FnOnce(H) -> Status,
    ) -> Result<Status, NotRun> {
        const WHAT: &str = "a function another plugin calls";
        lockcheck::assert_free(self.id(), WHAT);
        let _entered = crash::enter(self.tag, nested).map_err(|why| match why {
            crash::Refused::TooDeep => NotRun::TooDeep,
            crash::Refused::Reentered | crash::Refused::InUse => NotRun::Busy,
        })?;
        // Its status once it began: until it returned, that of a failure in the middle.
        let ran = Cell::new(None);
        let f = |held| {
            if self.takes_calls() {
                ran.set(Some(status::PANICKED));
                ran.set(Some(f(held)));
            }
            status::OK
        };
        match self.serialized.as_ref().filter(|_| locked) {
            None => {
                self.run(held, f);
            }
            Some(serial) if nested && !no_wait::active() => {
                let mut call = Some((held, f));
                match self.lock_or_help(serial, WHAT, Some((u32::MAX, true)), &mut call) {
                    Ok(_lock) => {
                        if let Some((held, f)) = call.take() {
                            self.run(held, f);
                        }
                    }
                    // It ran on the lock's holder, or could not nest deeper there.
                    Err(status::OK) => {}
                    Err(_) if ran.get().is_none() => return Err(NotRun::Busy),
                    Err(_) => {}
                }
            }
            Some(serial) => {
                let _lock = serial.lock_or_refuse(&mut held).ok_or(NotRun::Busy)?;
                self.run(held, f);
            }
        }
        ran.get().ok_or(NotRun::Stopped)
    }

    /// Tells the console of a panic in a function another plugin called. A native plugin stays
    /// enabled, as after a panic in an event handler: what a caller sends must not turn off
    /// what it calls. A child is disabled; its hosting plugin decides what becomes of it.
    pub(crate) fn function_panicked(&self) {
        if self.survives_events() {
            self.panicked_for_others();
        } else {
            self.panicked(status::PANICKED, "a function another plugin called", None);
        }
    }

    /// Takes the lock of a serialized plugin for `call`, or hands `call` to the thread holding
    /// it when that thread waits for this one, which cannot serve it: the holder runs it nested
    /// in its own call ([`serial_lock::Lock::Help`]). `Err` with the call's status when it ran
    /// there.
    fn lock_or_help<'s, H: context::Held, F: FnOnce(H) -> Status>(
        &self,
        serial: &'s SerialLock,
        what: &str,
        event: Option<(u32, bool)>,
        call: &mut Option<(H, F)>,
    ) -> Result<serial_lock::SerialGuard<'s>, Status> {
        loop {
            let Some((held, _)) = call.as_mut() else {
                return Err(status::PANICKED);
            };
            let holder = match serial.lock(held) {
                serial_lock::Lock::Held(guard) => return Ok(guard),
                serial_lock::Lock::Help(holder) => holder,
            };
            let state = events::bus::CallState::current();
            let mut ran = None;
            let helped = serial.help(&holder, &mut || {
                if !serial.held_here() {
                    return false;
                }
                let Some((held, f)) = call.take() else {
                    return false;
                };
                ran = Some(self.run_helped(what, event, held, f, state));
                true
            });
            match helped {
                serial_lock::Helped::Held(guard) => return Ok(guard),
                serial_lock::Helped::Again => {}
                serial_lock::Helped::Ran => {
                    let (result, state) = ran.unwrap_or((status::PANICKED, state));
                    state.resume();
                    if result == status::WRONG_PHASE && event.is_some_and(|(k, _)| k != u32::MAX) {
                        self.refuse(crash::Refused::InUse, what, event);
                        return Err(events::failure::UNDECIDED);
                    }
                    return Err(self.panicked(result, what, event));
                }
            }
        }
    }

    /// Runs a call a waiting thread handed to this one, which holds the plugin's lock: nested
    /// in this thread's call, with the waiting handler's event state, which it gives back.
    fn run_helped<H: context::Held>(
        &self,
        what: &str,
        event: Option<(u32, bool)>,
        held: H,
        f: impl FnOnce(H) -> Status,
        state: events::bus::CallState,
    ) -> (Status, events::bus::CallState) {
        lockcheck::assert_free(self.id(), what);
        let _entered = match crash::enter(self.tag, true) {
            Ok(entered) => entered,
            Err(refused) => return (self.refuse(refused, what, event), state),
        };
        let live = held.live();
        let out = events::bus::with_call_state(state, || self.run(held, f));
        context::forget_live(live);
        out
    }

    fn run<H>(&self, held: H, f: impl FnOnce(H) -> Status) -> Status {
        if self.timing.is_on() {
            self.timing.time(|| f(held))
        } else {
            f(held)
        }
    }

    /// Disables the plugin when the call that gave `result` panicked, unless it was the handler
    /// of an `event` ([`Plugin::handler_panicked`]); the others hear that its APIs are gone.
    fn panicked(&self, result: Status, what: &str, event: Option<(u32, bool)>) -> Status {
        if result != status::PANICKED {
            return result;
        }
        if let Some((kind, _)) = event.filter(|(k, _)| *k != u32::MAX && self.survives_events()) {
            self.handler_panicked(kind);
        } else if self.enabled.swap(false, Ordering::AcqRel) {
            self.set_stopped(Some(format!("it panicked in {what}")));
            log::error!(
                "Plugin {} panicked in {what} and is disabled; the server keeps running",
                self.id()
            );
            if let Some((inner, _)) = Inner::resolve(self.abi_id) {
                inner.tell_apis(self.local, false);
            }
        }
        result
    }
}
