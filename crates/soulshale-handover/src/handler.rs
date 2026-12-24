//! Plugin code that keeps a world from the threads that wait for it (module docs of `lend`,
//! kept worlds).

use super::{Core, local, lock};
use crate::bell::{self, Doorbell};
use crate::sync::{Arc, Duration, Instant, now};

/// How long plugin code may keep a world from a thread that waits for it: as long as Paper
/// lets its main thread stand still before it warns.
const KEPT_AT_MOST: Duration = if cfg!(test) {
    Duration::from_millis(500)
} else {
    crate::HANG_AFTER
};

/// Whether this thread runs plugin code outside host calls, until the value drops
/// ([`Doorbell::plugin_code`] shows it to the threads that wait).
#[derive(Debug)]
pub(super) struct Handler {
    /// What it was before; `None` when it did not change.
    before: Option<bool>,
}

impl Handler {
    /// Plugin code starts.
    pub(super) fn enter() -> Handler {
        Handler::set(true)
    }

    /// A host call of plugin code starts.
    pub(super) fn pause() -> Handler {
        Handler::set(false)
    }

    fn set(runs: bool) -> Handler {
        let changed = local(|l| l.plugin_code.replace(runs) != runs) == Some(true);
        if changed {
            bell::turn_plugin_code();
        }
        Handler {
            before: changed.then_some(!runs),
        }
    }
}

impl Drop for Handler {
    fn drop(&mut self) {
        if let Some(before) = self.before {
            local(|l| l.plugin_code.set(before));
            bell::turn_plugin_code();
        }
    }
}

/// The plugin code that kept a world since a thread's wait saw it first.
#[derive(Default)]
pub(super) struct Kept(Option<(u64, u64, Instant)>);

impl Kept {
    /// Whether the same plugin code, in no host call meanwhile, keeps the world of `core` for
    /// longer than [`KEPT_AT_MOST`] now: it may wait for this thread, which nothing here shows.
    pub(super) fn too_long(&mut self, core: &Core) -> bool {
        let Some((thread, code)) = keeper(core).as_ref().and_then(bell::plugin_code_behind) else {
            self.0 = None;
            return false;
        };
        let at = now();
        match self.0 {
            Some((t, c, since)) if (t, c) == (thread, code) => {
                at.duration_since(since) >= KEPT_AT_MOST
            }
            _ => {
                self.0 = Some((thread, code, at));
                false
            }
        }
    }
}

/// The thread that has the world of `core` now.
fn keeper(core: &Core) -> Option<Arc<Doorbell>> {
    core.holder_or_owner()
        .or_else(|| Some(Arc::clone(lock(&core.state).open.last()?.holder())))
}
