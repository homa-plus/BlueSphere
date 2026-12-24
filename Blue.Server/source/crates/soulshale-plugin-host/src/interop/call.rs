//! A call of another plugin's function at once, on the caller's thread, with what the caller's
//! context owns. It takes the provider's lock when the provider is serialized; a wait for it
//! lends the caller's world, and one that would close a cycle ends the call with `BUSY`
//! ([`crate::serial_lock::SerialLock::lock_or_refuse`]). A caller may ask for no wait at all
//! ([`crate::no_wait`]).

use std::sync::Arc;

use soulshale_abi::interop::{
    FunctionCall, call_flag, function_flag, interop_limits, interop_status,
};
use soulshale_abi::{self as abi, Bytes, Status, Str, status};

use super::{Target, Who, check_size, stopped};
use crate::api::{Error, Result};
use crate::context::{self, CallCtx};
use crate::enter::NotRun;
use crate::{Inner, no_wait, sink};

/// The most bytes of an error's text.
const MAX_ERROR: usize = 4096;

/// The bytes a provider writes as its answer.
#[derive(Default)]
pub(super) struct Answer {
    data: Vec<u8>,
    /// It wrote more than an answer may have; `data` keeps the first bytes.
    over: bool,
}

impl Answer {
    pub(super) fn of(data: &[u8]) -> Answer {
        Answer {
            data: data.to_vec(),
            over: false,
        }
    }

    pub(super) fn write(&mut self, bytes: &[u8]) {
        let room = (interop_limits::MAX_DATA as usize).saturating_sub(self.data.len());
        if bytes.len() > room {
            self.over = true;
        } else if !self.over {
            self.data.extend_from_slice(bytes);
        }
    }

    /// What the caller gets for the `result` of a function that ran.
    pub(super) fn end(self, target: &Target, result: Status) -> Result<Vec<u8>> {
        let what = || format!("{} of {}", target.name(), target.api.provider.id());
        let unclear = |why: &str| {
            Err(Error::new(
                interop_status::UNCLEAR,
                format!(
                    "{} {why}; what it was asked to do may have happened",
                    what()
                ),
            ))
        };
        match result {
            status::OK if self.over => unclear("answered with more than 1 MiB"),
            status::OK => Ok(self.data),
            status::PANICKED => unclear("failed in the middle of the call"),
            interop_status::PENDING => unclear("did not answer a call that waits for it"),
            _ => {
                let text = self.data.get(..MAX_ERROR).unwrap_or(&self.data);
                let text = String::from_utf8_lossy(text);
                let text = match text.trim() {
                    "" => format!("{} failed (status {result})", what()),
                    text => text.to_owned(),
                };
                Err(Error::new(result, text))
            }
        }
    }
}

impl Inner {
    /// What every call checks before anything of it is kept: that `caller` may call now, the
    /// request's size, that the function is there and runs, and the caller's rights.
    pub(super) fn callable(&self, caller: &Who, function: u64, data: &[u8]) -> Result<Target> {
        let loading = &caller.plugin.loading;
        if !self.is_running() || loading.load(std::sync::atomic::Ordering::Acquire) {
            return Err(Error::new(
                status::WRONG_PHASE,
                "functions of other plugins are called from enable on",
            ));
        }
        check_size(data.len())?;
        let target = self.interop.resolve(function)?;
        if !target.api.provider.runs() {
            return Err(stopped(&target.api));
        }
        self.interop.check_access(caller, &target)?;
        Ok(target)
    }

    /// `interop.call`; `flags`: those of [`call_flag`] in the request.
    pub(crate) fn call_api(
        &self,
        caller: &Who,
        ctx: abi::Ctx,
        (function, flags): (u64, u32),
        data: &[u8],
    ) -> Result<Vec<u8>> {
        let _no_wait = (flags & call_flag::NO_WAIT != 0).then(|| no_wait::set(true));
        let target = self.callable(caller, function, data)?;
        let provider = Arc::clone(&target.api.provider.plugin);
        let flags = target.function().flags;
        let concurrent = flags & function_flag::CONCURRENT != 0;
        let native = provider.parent.is_none() && target.api.provider.hosted.is_none();
        if soulshale_handover::generating() && !(concurrent && native) {
            return Err(busy(&target, "cannot run during world generation"));
        }
        // A thread's own context owns nothing.
        let own = ctx.is_null() || context::thread_plugin(ctx).is_some();
        // SAFETY: checked against the contexts of this thread's running callbacks.
        let mut held = (!own)
            .then(|| unsafe { context::ctx(ctx) })
            .map(|held| held.ok_or_else(Error::wrong_phase))
            .transpose()?;
        let mut nested = match held.as_mut() {
            Some(held) => held.nested(&provider),
            None => CallCtx::new(None, &provider),
        };
        let mut answer = Answer::default();
        let told = if no_wait::active() {
            call_flag::NO_WAIT
        } else {
            0
        };
        let ended = provider.enter_function(
            flags & function_flag::NESTED != 0,
            !concurrent,
            &mut nested,
            |ctx: &mut CallCtx<'_, '_>| {
                run(&target, caller, (told, 0), data, ctx.as_raw(), &mut answer)
            },
        );
        match ended {
            Ok(result) => {
                if result == status::PANICKED {
                    provider.function_panicked();
                }
                answer.end(&target, result)
            }
            Err(NotRun::Busy) if no_wait::active() => {
                Err(busy(&target, "is at work and this call must not wait"))
            }
            Err(NotRun::Busy) => Err(busy(&target, "is in a call that waits for this one")),
            Err(NotRun::Stopped) => Err(stopped(&target.api)),
            Err(NotRun::TooDeep) => Err(Error::new(
                status::LIMIT,
                format!(
                    "calls between plugins are nested deeper than {}",
                    abi::limits::MAX_CALL_DEPTH
                ),
            )),
        }
    }
}

fn busy(target: &Target, why: &str) -> Error {
    Error::new(
        interop_status::BUSY,
        format!(
            "{} {why}, so {} did not run; call_later does not wait",
            target.api.provider.id(),
            target.name()
        ),
    )
}

/// Runs a function; `call`: its flags and its number for `answer`. The caller made this thread
/// one that is in the provider.
pub(super) fn run(
    target: &Target,
    caller: &Who,
    (flags, call): (u32, u64),
    data: &[u8],
    ctx: abi::Ctx,
    answer: &mut Answer,
) -> Status {
    let record = FunctionCall {
        size: abi::size_of::<FunctionCall>(),
        flags,
        function: target.index,
        caller_kind: caller.kind(),
        call,
        caller: Str::new(caller.id()),
        data: Bytes::new(data),
    };
    sink::with_byte_sink(
        |bytes| answer.write(bytes),
        |sink| {
            // SAFETY: the provider's function with its data, which the API keeps; the record,
            // the context and the sink are valid for the call.
            unsafe { (target.api.run)(target.api.user.ptr(), ctx, &raw const record, sink) }
        },
    )
}
