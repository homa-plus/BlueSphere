//! `soulshale.events`: the host side of [`soulshale_abi::events`].

use std::sync::atomic::Ordering;

use soulshale_abi::events::{Events, SubscribeSpec, event};
#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the definition's types"
)]
use soulshale_abi::{
    Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut, ItemStack,
    Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid, Value, Vec3,
    WorldHandle,
};

soulshale_abi::soulshale_events!(crate::api::generate::host_interface {
    global EventsGlobal, read EventsRead, write EventsWrite, host EventsHost;
});

mod client;
mod containers;
pub(crate) mod convert;
mod extra;
pub(crate) mod game;
mod gameplay;
mod player_items;
pub(crate) mod systems;
mod text;

/// The longest plugin event name in bytes.
const MAX_NAME: usize = 256;

/// The index of a plugin event's kind.
fn custom_index(kind: u32) -> crate::api::Result<usize> {
    kind.checked_sub(event::FIRST_CUSTOM)
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| crate::api::Error::invalid("not a plugin event kind (events.kind_of)"))
}

/// Fires a plugin event with the subjects of the callback of `ctx`; `source`: the plugin whose
/// handlers get none, and who fired it.
fn fire_custom(
    inner: &crate::Inner,
    ctx: Ctx,
    index: usize,
    source: (Option<u32>, &str),
    data: &[u8],
) -> crate::api::Result<bool> {
    // SAFETY: checked against the contexts of this thread's running callbacks.
    let mut held = (!ctx.is_null())
        .then(|| unsafe { crate::context::ctx(ctx) })
        .map(|held| held.ok_or_else(crate::api::Error::wrong_phase))
        .transpose()?;
    let world = held
        .as_mut()
        .and_then(|c| crate::context::reborrow(&mut c.world));
    inner
        .fire_custom(index, source, data, world, false)
        .map_err(|code| match code {
            soulshale_abi::interop::interop_status::BUSY => crate::api::Error::new(
                code,
                "a plugin that hears the event is at work and this call must not wait, so nobody heard it",
            ),
            code => code.into(),
        })
}

impl EventsHost for crate::api::HostCall<'_> {
    fn subscribe(&self, spec: &SubscribeSpec) -> crate::api::Result<u64> {
        // Since 1.14 also after `load`: the subscriptions are a snapshot replaced under the
        // bus's writer lock, so a dispatch takes no lock either way.
        let late = !self.inner.may_register(self.plugin);
        if late && (!self.inner.is_running() || !self.plugin.enabled.load(Ordering::Acquire)) {
            return Err(crate::api::Error::new(
                soulshale_abi::status::WRONG_PHASE,
                "handlers are added in load or while the plugin is enabled",
            ));
        }
        if (spec.size as usize) < size_of::<SubscribeSpec>() {
            return Err(crate::api::Error::invalid("the spec is too small"));
        }
        if spec.kind < event::FIRST_CUSTOM && !self.inner.fires(spec.kind) {
            return Err(crate::api::Error::new(
                soulshale_abi::status::UNSUPPORTED,
                "this server never fires that event",
            ));
        }
        self.inner.events.add(self.plugin, spec)
    }

    fn unsubscribe(&self, handler: u64) -> crate::api::Result<()> {
        if self.inner.events.remove_id(self.plugin.local, handler) {
            Ok(())
        } else {
            Err(crate::api::Error::not_found(
                "no handler of this plugin with that handle",
            ))
        }
    }

    fn kind_of(&self, name: &str) -> crate::api::Result<u32> {
        if name.is_empty() || name.len() > MAX_NAME {
            return Err(crate::api::Error::invalid(
                "an event name has 1 to 256 bytes",
            ));
        }
        self.inner.events.custom_kind(name).ok_or_else(|| {
            crate::api::Error::new(soulshale_abi::status::LIMIT, "too many plugin events")
        })
    }

    fn fire(&self, ctx: Ctx, kind: u32, data: &[u8]) -> crate::api::Result<bool> {
        let source = (Some(self.plugin.local), self.plugin.id());
        fire_custom(self.inner, ctx, custom_index(kind)?, source, data)
    }

    fn publish(&self, ctx: Ctx, identity: u32, kind: u32, data: &[u8]) -> crate::api::Result<bool> {
        let index = custom_index(kind)?;
        crate::interop::check_size(data.len())?;
        let who = self.inner.interop.who(self.plugin, identity)?;
        let name = self.inner.events.custom_name(index).unwrap_or_default();
        if crate::events::namespace(&name) != Some(who.id()) {
            return Err(crate::api::Error::new(
                soulshale_abi::status::DENIED,
                format!("the event {name} is not one of {}", who.id()),
            ));
        }
        // The plugins of one host hear each other: its handlers get the event too.
        let except = (identity == 0).then_some(self.plugin.local);
        fire_custom(self.inner, ctx, index, (except, who.id()), data)
    }

    fn fired_kinds(&self, out: &mut dyn FnMut(&u32)) -> crate::api::Result<()> {
        let mut kinds: Vec<u32> = soulshale_abi::meta::EVENT_RECORDS
            .iter()
            .map(|r| r.kind)
            .filter(|&kind| self.inner.fires(kind))
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        for kind in &kinds {
            out(kind);
        }
        Ok(())
    }

    fn take_stages(&self, ctx: Ctx) -> crate::api::Result<bool> {
        Ok(crate::events::bus::take_stages(ctx))
    }

    fn set_armed(&self, handler: u64, armed: bool) -> crate::api::Result<()> {
        if self
            .inner
            .events
            .set_armed(self.plugin.local, handler, armed)
        {
            Ok(())
        } else {
            Err(crate::api::Error::not_found(
                "no handler of this plugin with that handle",
            ))
        }
    }

    fn has_handlers(&self, kind: u32) -> crate::api::Result<bool> {
        let events = &self.inner.events;
        let index = kind
            .checked_sub(event::FIRST_CUSTOM)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| events.is_custom(*i))
            .ok_or_else(|| {
                crate::api::Error::invalid("not a plugin event kind (events.kind_of)")
            })?;
        // Only a sandboxed plugin needs the name.
        if self.plugin.parent.is_some()
            && !events
                .custom_name(index)
                .is_some_and(|name| self.plugin.hears_of_handlers(&name))
        {
            return Err(crate::api::Error::new(
                soulshale_abi::status::DENIED,
                "a sandboxed plugin asks only about events named after itself",
            ));
        }
        Ok(events.listeners(index).others(self.plugin.local))
    }

    fn fire_voice(&self, kind: u32, player: Uuid, whispering: bool) -> crate::api::Result<bool> {
        if !matches!(
            kind,
            event::VOICE_CONNECTED | event::VOICE_DISCONNECTED | event::VOICE_SPEAK
        ) {
            return Err(crate::api::Error::invalid("not a voice chat event kind"));
        }
        Ok(self.inner.voice_event(kind, player.to_u128(), whispering))
    }
}
