//! Child plugins (`soulshale.hosting` 1.1): plugins a plugin runs inside itself (a sandboxed
//! layer), each with an identity of its own. A child is an entry of the plugin list without a
//! library: the host attributes its calls (timings, crash state, `/plugins`, its registrations)
//! like a native plugin's, while its hosting plugin runs its lifecycle and calls into the host
//! with the child's id. Removing a child drops what it registered as an unload does.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_abi::hosting::{ChildPlugin, child_state, hosting_limits};
use soulshale_abi::{self as abi, status};

use crate::api::generate::str_arg;
use crate::api::{Error, Result};
use crate::loader::{Manifest, Threading};
use crate::switch::TURNED_OFF;
use crate::{Inner, Plugin, entry, off};

/// Why a crashed child does not run.
const CRASHED: &str = "it crashed";

/// The longest name, version, group or website of a child.
const MAX_SHORT: usize = 256;
/// The longest description or author list of a child.
const MAX_LONG: usize = 4096;

/// A string of the record, checked and copied.
fn text(s: abi::Str, max: usize, what: &str) -> Result<String> {
    // SAFETY: the plugin's strings are valid for the call (the contract of the ABI).
    let s = unsafe { str_arg(s) }?;
    if s.len() > max {
        return Err(Error::invalid(format!("the child's {what} is too long")));
    }
    Ok(s.to_owned())
}

/// The manifest of a child from its record.
fn manifest(spec: &ChildPlugin) -> Result<Manifest> {
    if (spec.size as usize) < size_of::<ChildPlugin>() {
        return Err(Error::invalid("the child record is too small"));
    }
    let id = text(spec.id, 64, "id")?;
    if !crate::loader::valid_id(&id) {
        return Err(Error::invalid(
            "a child's id is 1 to 64 of a-z, 0-9, _ and -",
        ));
    }
    if crate::loader::reserved_child_id(&id) {
        return Err(Error::invalid(format!(
            "the id {id} is reserved: plugin packages and the system use folders of that name"
        )));
    }
    let authors = text(spec.authors, MAX_LONG, "author list")?;
    Ok(Manifest {
        name: text(spec.name, MAX_SHORT, "name")?,
        version: text(spec.version, MAX_SHORT, "version")?,
        api: (abi::ABI_MAJOR, abi::ABI_MINOR),
        library: String::new(),
        depends: Vec::new(),
        soft_depends: Vec::new(),
        threading: Threading::Concurrent,
        uses: Vec::new(),
        provides: Vec::new(),
        description: text(spec.description, MAX_LONG, "description")?,
        authors: authors
            .split(", ")
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect(),
        website: text(spec.website, MAX_SHORT, "website")?,
        id,
        sleep_safe: false,
    })
}

impl Inner {
    /// `add_child`: a new child of `parent` in the state `LOADING`.
    pub(crate) fn add_child(
        &self,
        parent: &Arc<Plugin>,
        spec: &ChildPlugin,
    ) -> Result<abi::PluginId> {
        if parent.parent.is_some() {
            return Err(Error::new(
                status::UNSUPPORTED,
                "a child plugin has no children",
            ));
        }
        let manifest = manifest(spec)?;
        let group = text(spec.group, MAX_SHORT, "group")?;
        let group = (!group.is_empty()).then_some(group);
        let sha256 = text(spec.sha256, 64, "SHA-256")?;
        let key = off::key(Some(group.as_deref().unwrap_or("plugin")), &manifest.id);
        if self.off.contains(&key) {
            self.list_off(&manifest, group.as_deref(), TURNED_OFF);
            return Err(Error::new(
                status::DENIED,
                format!("it is turned off; /soulshale plugins enable {key} turns it on"),
            ));
        }
        let mut plugins = self.plugins.write().unwrap_or_else(PoisonError::into_inner);
        let live = |p: &&Arc<Plugin>| !p.removed.load(Ordering::Acquire);
        if plugins.iter().filter(live).any(|p| p.id() == manifest.id) {
            return Err(Error::invalid(format!(
                "the plugin id {} is in use",
                manifest.id
            )));
        }
        if self.is_hosted_id(&manifest.id) {
            return Err(Error::invalid(format!(
                "a hosted plugin has the id {}",
                manifest.id
            )));
        }
        let children = plugins
            .iter()
            .filter(live)
            .filter(|p| p.parent.as_ref().is_some_and(|q| q.local == parent.local))
            .count();
        if children >= hosting_limits::MAX_HOSTED_PLUGINS as usize {
            return Err(Error::new(status::LIMIT, "too many child plugins"));
        }
        let local = u32::try_from(plugins.len())
            .ok()
            .filter(|l| *l <= 0xffff)
            .ok_or_else(|| Error::new(status::LIMIT, "too many plugins"))?;
        let data_dir = parent.data_dir.join(&manifest.id);
        soulshale_platform::fs::create_dir_all(&data_dir)
            .map_err(|e| Error::new(status::ERROR, format!("{}: {e}", data_dir.display())))?;
        let abi_id = (u32::from(self.index) << 16) | local;
        let info = entry::Entry::child(spec.flags);
        plugins.push(Arc::new(Plugin {
            parent: Some(Arc::clone(parent)),
            group,
            loading: AtomicBool::new(true),
            threads: AtomicBool::new(true),
            ..Plugin::new(manifest, (local, abi_id), data_dir, sha256, info)
        }));
        drop(plugins);
        // Its plugins run threads of their own: the first one may ask for a world while the
        // handler that waits for it runs already.
        parent.threads.store(true, Ordering::Relaxed);
        self.unlist(&key);
        Ok(abi_id)
    }

    /// A child of `parent` by its id.
    pub(crate) fn child_of(&self, parent: &Plugin, child: abi::PluginId) -> Result<Arc<Plugin>> {
        let same_host = usize::try_from(child >> 16).ok() == Some(usize::from(self.index));
        same_host
            .then(|| self.plugin(child & 0xffff))
            .flatten()
            .filter(|p| p.parent.as_ref().is_some_and(|q| q.local == parent.local))
            .filter(|p| !p.removed.load(Ordering::Acquire))
            .ok_or_else(|| Error::not_found("no child plugin of this plugin with that id"))
    }

    /// `remove_child`.
    pub(crate) fn remove_child(&self, parent: &Plugin, child: abi::PluginId) -> Result<()> {
        let child = self.child_of(parent, child)?;
        self.drop_child(&child);
        Ok(())
    }

    /// `set_child_state`.
    pub(crate) fn set_child_state(
        &self,
        parent: &Plugin,
        child: abi::PluginId,
        state: u32,
    ) -> Result<()> {
        let child = self.child_of(parent, child)?;
        let (loading, enabled, why) = match state {
            child_state::LOADING => (true, true, None),
            child_state::ENABLED => (false, true, None),
            // One that crashed before stays known as crashed.
            child_state::DISABLED => (
                false,
                false,
                child.stopped_by().or_else(|| Some("it is disabled".into())),
            ),
            child_state::CRASHED => (false, true, Some(CRASHED.into())),
            _ => return Err(Error::invalid("unknown child state")),
        };
        child.set_stopped(why);
        child.loading.store(loading, Ordering::Release);
        child.enabled.store(enabled, Ordering::Release);
        match state {
            // Its hosting plugin answers its events, but nobody its functions.
            child_state::CRASHED => self.withdraw_apis_of(child.local),
            child_state::ENABLED | child_state::DISABLED => self.tell_apis(child.local, enabled),
            _ => {}
        }
        Ok(())
    }

    /// Removes the children of a plugin that is removed itself.
    pub(crate) fn remove_children(&self, local: u32) {
        let children: Vec<Arc<Plugin>> = self
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|p| p.parent.as_ref().is_some_and(|q| q.local == local))
            .filter(|p| !p.removed.load(Ordering::Acquire))
            .cloned()
            .collect();
        for child in children {
            self.drop_child(&child);
        }
    }

    /// Removes a child; one that was turned off or crashed stays listed, so an operator finds
    /// it and can turn it on again.
    fn drop_child(&self, child: &Plugin) {
        self.unload(child);
        let why = if self.off.contains(&child.key()) {
            TURNED_OFF
        } else if child.stopped_by().is_some_and(|why| why == CRASHED) {
            CRASHED
        } else {
            return;
        };
        self.list_off(&child.manifest, child.group.as_deref(), why);
    }

    /// Disables a plugin, drops its registrations and its commands, and refuses its id.
    pub(crate) fn unload(&self, plugin: &Plugin) {
        plugin.loading.store(false, Ordering::Release);
        plugin.enabled.store(false, Ordering::SeqCst);
        self.forget(plugin.local);
        plugin.removed.store(true, Ordering::SeqCst);
        // Again after the flag: a report set meanwhile got in before `set` saw it, and so did
        // a chunk captured meanwhile.
        crate::hang_report::remove_plugin(plugin.abi_id);
        crate::api::chunks::drop_captures(plugin.abi_id);
    }
}

#[cfg(test)]
#[path = "children_tests.rs"]
pub(crate) mod tests;
