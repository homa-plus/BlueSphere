//! What a plugin owns in the host, and that it goes with the plugin.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use crate::{Inner, hang_report};

impl Inner {
    /// Removes everything a plugin registered (after a failed load or enable, and when it is
    /// turned off).
    pub(crate) fn forget(&self, local: u32) {
        self.drop_registered(local);
        self.populators
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(p, _)| *p != local);
        self.registry_modifiers.remove_plugin(local);
        self.service_users
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|u| u.provider != local);
        self.commands.forget_plugin(local);
    }

    /// Drops what a plugin registered here and in the server, for every way it can stop: turned
    /// off, failed, restarted or replaced by its next build. The callers do the rest: the
    /// commands, whose trees a reload replaces one by one, and what the server read at its start.
    ///
    /// It names every field of the host: whoever adds one says here what becomes of a stopped
    /// plugin's part of it.
    pub(crate) fn drop_registered(&self, local: u32) {
        let Inner {
            events,
            packets,
            clicks,
            permission,
            permission_defaults: _, // `drop_permission_defaults`
            services,
            contracts,
            interop: _, // `drop_interop`
            hosted: _,  // `set_hosted`
            service_users,
            channels,
            tasks,
            // The server's part; it ends the grants too (`PluginHost::drop_plugin_grants`).
            server: _,
            grants: _,
            // The callers'.
            commands: _,
            registry_modifiers: _,
            populators: _,
            generator: _,
            named_generators: _,
            density_functions: _,
            player_data: _,
            data_packs: _,
            deferred_packs: _,
            // No plugin's own.
            announced_permissions: _,
            index: _,
            dir: _,
            settings: _,
            plugins: _,
            called: _,
            phase: _,
            reloading: _,
            restarting: _,
            restart: _,
            cookie_requests: _,
            failed: _,
            off: _,
            packages: _,
            switches: _,
            required: _,
            generator_failures: _,
            tick: _,
            event_changes: _,
            dev_copies: _,
        } = self;
        self.remove_children(local);
        self.drop_interop(local);
        if let Some(plugin) = self.plugin(local) {
            // Before the server drops its part: a queued write that applies meanwhile either sees
            // it or registers what the server drops then.
            plugin.tag.stop();
            hang_report::remove_plugin(plugin.abi_id);
            crate::api::chunks::drop_captures(plugin.abi_id);
            plugin.keeps_awake.store(false, Ordering::Relaxed);
            if let Some(server) = self.server() {
                server.plugin_disabled(plugin.id(), plugin.abi_id);
            }
        }
        events.remove_plugin(self, local);
        packets.forget_plugin(local);
        tasks.drop_plugin(self, local);
        clicks.drop_plugin(local);
        services
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|s| s.plugin != local);
        // Those that use a service of this plugin still hold its table.
        service_users
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|u| u.user != local);
        contracts.remove_plugin(self, local);
        channels
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(p, _)| *p != local);
        self.set_hosted(local, Vec::new());
        let mut permission = permission.write().unwrap_or_else(PoisonError::into_inner);
        if permission.as_ref().is_some_and(|p| p.plugin == local) {
            *permission = None;
        }
        drop(permission);
        self.drop_permission_defaults(local);
    }
}

#[cfg(test)]
#[path = "owned_tests.rs"]
mod tests;
