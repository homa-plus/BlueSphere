//! Who holds a chunk capture, and when it goes.

#![allow(clippy::unwrap_used, reason = "a test: a failed step fails it")]

use std::sync::Arc;

use soulshale_abi::Status;

use super::{ChunkCaptured, ChunkRead, add_capture, held_capture, take_capture};
use crate::api::route::tests::plugin_named;
use crate::context::{Caller, Calling};
use crate::{Plugin, PluginHost};

/// A captured chunk; the test counts the references to what it shares.
struct Fake(#[expect(dead_code, reason = "held for its count")] Arc<()>);

impl ChunkCaptured for Fake {
    fn nbt(&self) -> Result<Option<Vec<u8>>, Status> {
        Ok(None)
    }

    fn read(&self, _: &mut ChunkRead<'_>, _: bool) -> Result<(), Status> {
        Ok(())
    }
}

/// Captures a chunk in a call of `plugin`.
fn capture(plugin: &Plugin, shared: &Arc<()>) -> crate::api::Result<u64> {
    let _calling = Calling::new(Some(Caller::of(plugin, 0)));
    add_capture(Arc::new(Fake(Arc::clone(shared))))
}

/// A capture its plugin queued comes too late for a build that stopped since, also when the plugin
/// is there again (a restart, a reload).
#[test]
fn a_queued_capture_of_a_stopped_build_is_refused() {
    let host = PluginHost::empty();
    let plugin = plugin_named(&host, "one", None);
    let shared = Arc::new(());
    let caller = Caller::of(&plugin, 0).queued();
    let queued = || {
        let _calling = Calling::new(Some(caller));
        add_capture(Arc::new(Fake(Arc::clone(&shared))))
    };
    let held = queued().unwrap();
    host.inner.drop_registered(plugin.local);
    assert!(held_capture(plugin.abi_id, held).is_none());
    assert!(queued().is_err());
    assert_eq!(Arc::strong_count(&shared), 1);
}

#[test]
fn a_capture_belongs_to_its_plugin_and_goes_with_it() {
    let host = PluginHost::empty();
    let [one, other] = ["one", "other"].map(|id| plugin_named(&host, id, None));
    let shared = Arc::new(());
    let mine = capture(&one, &shared).unwrap();
    let also_mine = capture(&one, &shared).unwrap();
    let theirs = capture(&other, &shared).unwrap();

    // Read as often as wanted, by its own plugin only.
    for _ in 0..3 {
        assert!(held_capture(one.abi_id, mine).is_some());
    }
    assert!(held_capture(other.abi_id, mine).is_none());
    assert!(held_capture(one.abi_id, theirs).is_none());
    assert!(held_capture(one.abi_id, u64::MAX).is_none());

    // Completed or released, the handle is gone.
    assert!(take_capture(mine).is_some());
    assert!(held_capture(one.abi_id, mine).is_none());
    assert_eq!(Arc::strong_count(&shared), 3);

    // One being read when its plugin is disabled ends with the read.
    let reading = held_capture(one.abi_id, also_mine).unwrap();
    host.inner.unload(&one);
    assert!(held_capture(one.abi_id, also_mine).is_none());
    assert_eq!(Arc::strong_count(&shared), 3);
    drop(reading);
    assert_eq!(Arc::strong_count(&shared), 2);

    assert!(capture(&one, &shared).is_err(), "it is disabled");
    assert_eq!(Arc::strong_count(&shared), 2);
    assert!(held_capture(other.abi_id, theirs).is_some());
    host.inner.unload(&other);
    assert_eq!(Arc::strong_count(&shared), 1);
}
