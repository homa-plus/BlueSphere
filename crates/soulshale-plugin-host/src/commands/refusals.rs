//! The calls a running command is refused (`WRONG_OWNER`): the console names the plugin, the
//! command and the reason. The player only reads the text the plugin answers with.

use std::cell::RefCell;
use std::sync::PoisonError;

use rustc_hash::FxHashMap;

use crate::api::generate::report_refusal_in;
use crate::context::CallCtx;
use crate::lockcheck::CheckedMutex;

thread_local! {
    /// The innermost command this thread runs: its callback ([`CallCtx::serial`]) and its first
    /// word. The arguments stay out of the log, as they may hold a password.
    static RUNNING: RefCell<Option<(u64, String)>> = const { RefCell::new(None) };
}

/// Marks a command as running on this thread until it drops.
pub(super) struct Running(Option<(u64, String)>);

impl Running {
    pub(super) fn start(ctx: &CallCtx<'_, '_>, line: &str) -> Running {
        let name = line.trim_start_matches('/').split_whitespace().next();
        let name = name.unwrap_or_default().to_owned();
        Running(RUNNING.replace(Some((ctx.serial(), name))))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(self.0.take());
    }
}

/// How often each command of a plugin was refused a call; every power of two is reported.
#[derive(Debug)]
pub(crate) struct Refusals(CheckedMutex<FxHashMap<String, u64>>);

impl Default for Refusals {
    fn default() -> Refusals {
        Refusals(CheckedMutex::new(
            "the refused calls of a plugin's commands",
            FxHashMap::default(),
        ))
    }
}

/// Reports a call of `ctx` that was refused for `reason`, when a command made it.
pub(crate) fn report_refused(ctx: &CallCtx<'_, '_>, reason: &str) {
    let name = RUNNING.with_borrow(|running| {
        running
            .as_ref()
            .filter(|(serial, _)| *serial == ctx.serial())
            .map(|(_, name)| name.clone())
    });
    let Some(name) = name else { return };
    let count = {
        let refusals = &ctx.plugin.refusals.0;
        let mut counts = refusals.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(name.clone()).or_default();
        *count += 1;
        *count
    };
    if count.is_power_of_two() {
        report_refusal_in(format!(
            "plugin {}: the command /{name} was refused a call ({count} so far): {reason}",
            ctx.plugin.id()
        ));
    }
}
