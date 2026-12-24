//! Calls between plugins that refuse instead of waiting ([`call_flag::NO_WAIT`]). The host sees
//! whom a thread waits for only when it waits in the host. A thread that waits inside a plugin
//! (a join, a future) for one that calls another plugin closes a cycle nobody sees, so the
//! caller says that its call must not wait.
//!
//! [`call_flag::NO_WAIT`]: soulshale_abi::interop::call_flag::NO_WAIT

use std::cell::Cell;

thread_local! {
    /// Whether this thread is in such a call.
    static NO_WAIT: Cell<bool> = const { Cell::new(false) };
}

/// Whether a call this thread makes must not wait for a plugin's lock.
pub(crate) fn active() -> bool {
    NO_WAIT.get()
}

/// Sets [`active`] for this thread until dropped.
pub(crate) struct Set(bool);

/// Every call this thread makes until the result is dropped refuses instead of waiting (`true`),
/// or may wait again (`false`).
pub(crate) fn set(on: bool) -> Set {
    Set(NO_WAIT.replace(on))
}

impl Drop for Set {
    fn drop(&mut self) {
        NO_WAIT.set(self.0);
    }
}
