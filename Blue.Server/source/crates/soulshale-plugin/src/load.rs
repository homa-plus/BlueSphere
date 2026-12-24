//! [`Load`]: what a plugin registers while it loads, and event subscriptions.

use std::ffi::c_void;
use std::marker::PhantomData;

use soulshale_abi::data::RegistryModifierSpec;
use soulshale_abi::{self as abi, EventHeader, Status, priority, status};

use crate::ctx::Ctx;
use crate::entry::{Handover, Mode, Serialized, drop_box, guard, report};
use crate::error::Result;
use crate::event::{Custom, Event, EventKind};
use crate::raw;
use crate::text::str;

type ModifyEntry = dyn Fn(&str, &str) -> Result<Option<String>> + Send + Sync;

unsafe extern "C" fn modify_entry(
    user: *mut c_void,
    _registry: abi::Str,
    entry: abi::Str,
    json: abi::Str,
    out: *const abi::TextOut,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the function's box; the strings and the out record are valid for
        // the call.
        let (f, entry, json, out) = unsafe {
            (
                &*user.cast::<Box<ModifyEntry>>(),
                str(entry),
                str(json),
                out.as_ref(),
            )
        };
        let Some(out) = out else {
            return status::INVALID_ARGUMENT;
        };
        let changed = f(entry, json).map(|json| {
            if let Some(json) = json {
                // SAFETY: the host's function takes its own state and the text for the call.
                unsafe { (out.set)(out.state, abi::Str::new(&json), abi::text_format::JSON) };
            }
        });
        report("a registry change", Some(changed))
    })
}

/// What a plugin registers in `load`: event handlers, commands, permissions, its config,
/// providers and services. `M` is the plugin's [`Mode`]: [`Serialized`] handlers get `&mut P`,
/// [`Concurrent`](crate::Concurrent) ones `&P`.
#[derive(Debug)]
pub struct Load<P, M = Serialized> {
    _plugin: PhantomData<fn() -> (P, M)>,
}

impl<P: Send + 'static, M: Mode<P>> Load<P, M> {
    pub(crate) fn new() -> Self {
        Load {
            _plugin: PhantomData,
        }
    }

    /// Subscribes to an event kind: `load.on::<event::PlayerJoin>().handle(..)`.
    pub fn on<E: EventKind>(&mut self) -> On<'_, P, M, E> {
        On {
            kind: E::KIND,
            priority: priority::NORMAL,
            flags: 0,
            _load: PhantomData,
        }
    }

    /// Subscribes to a plugin event by name (`myplugin:thing`), fired by any plugin with
    /// [`Ctx::fire`]. For events published with [`Ctx::publish`] take [`Load::on_plugin_event`].
    pub fn on_custom(&mut self, name: &str) -> Result<On<'_, P, M, Custom>> {
        let kind = self.event_kind(name)?;
        Ok(On {
            kind,
            priority: priority::NORMAL,
            flags: 0,
            _load: PhantomData,
        })
    }

    /// The kind of a plugin event by name, to fire it with [`Ctx::fire`].
    pub fn event_kind(&mut self, name: &str) -> Result<u32> {
        raw::events::kind_of(name)
    }

    /// Registers a command tree.
    pub fn command(&mut self, command: crate::Command<P, M>) -> Result<()> {
        crate::command::register(command)
    }

    /// Registers a permission node with its default.
    pub fn permission(&mut self, node: &str, default: crate::PermissionDefault) -> Result<()> {
        raw::commands::register_permission(node, default.to_raw())
    }

    /// Loads the plugin's `config.toml`, written from `defaults` when it does not exist yet.
    pub fn config(&mut self, defaults: &str) -> Result<crate::Config> {
        raw::data::config_load(defaults)?;
        Ok(crate::Config::new())
    }

    /// Changes entries of a data-driven registry (`minecraft:enchantment`) while the server
    /// starts, after the data packs are merged (Paper's `RegistryEntryAddEvent`): `f` gets the
    /// id and the JSON of `entry`, or of every entry with `None`, and returns the JSON that
    /// replaces it, or `None` to keep it. It runs once per entry and server start, without the
    /// plugin's state. Broken JSON and an error keep the entry.
    pub fn modify_registry(
        &mut self,
        registry: &str,
        entry: Option<&str>,
        f: impl Fn(&str, &str) -> Result<Option<String>> + Send + Sync + 'static,
    ) -> Result<()> {
        let user: Handover<Box<ModifyEntry>> = Handover::new(Box::new(f));
        let spec = RegistryModifierSpec {
            size: abi::size_of::<RegistryModifierSpec>(),
            registry: abi::Str::new(registry),
            entry: abi::Str::new(entry.unwrap_or_default()),
            run: modify_entry,
            drop: Some(drop_box::<Box<ModifyEntry>>),
            user: user.user(),
        };
        // SAFETY: the functions match `user`, which stays valid until the host drops it.
        user.settle(unsafe { raw::data::modify_registry(&spec) })
    }

    /// The key of a name, resolved once: `load.key("minecraft:gold_nugget")`.
    pub fn key(&mut self, name: &str) -> Result<crate::Key> {
        crate::Key::of(name)
    }

    /// Registers a plugin message channel (`namespace:path`) players may send on.
    pub fn channel(&mut self, channel: &str) -> Result<()> {
        raw::network::register_channel(channel)
    }
}

/// What a subscription borrows: the load and the kind.
type LoadOf<'l, P, M, E> = (&'l mut Load<P, M>, fn() -> E);

/// An event subscription being built ([`Load::on`]).
#[derive(Debug)]
#[must_use = "a subscription does nothing until `handle` registers it"]
pub struct On<'l, P, M, E> {
    kind: u32,
    priority: i32,
    flags: u32,
    _load: PhantomData<LoadOf<'l, P, M, E>>,
}

/// Handler priorities: lower runs first, [`Priority::MONITOR`] last and must not change the
/// event.
#[derive(Debug)]
pub struct Priority;

impl Priority {
    /// Runs first.
    pub const LOWEST: i32 = priority::LOWEST;
    /// Runs early.
    pub const LOW: i32 = priority::LOW;
    /// The default.
    pub const NORMAL: i32 = priority::NORMAL;
    /// Runs late.
    pub const HIGH: i32 = priority::HIGH;
    /// Runs last among the handlers that may change the event.
    pub const HIGHEST: i32 = priority::HIGHEST;
    /// Observes the outcome; must not change it.
    pub const MONITOR: i32 = priority::MONITOR;
}

/// Whether another plugin has an armed handler for a plugin event
/// ([`Load::event_kind`]): prepare a costly event only then. Cheap, from any thread. The plugin's
/// own handlers do not count. [`event::HandlersChanged`](crate::event::HandlersChanged) tells of
/// changes.
///
/// # Errors
/// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument) for a kind of the server;
/// [`ErrorCode::Denied`](crate::ErrorCode::Denied) in a WebAssembly plugin for an event whose name
/// does not begin with the plugin's id;
/// [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported) on a server before events 1.66.
pub fn has_handlers(kind: u32) -> Result<bool> {
    raw::events::has_handlers(kind)
}

/// A registered handler, to unsubscribe or rest it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Subscription(pub u64);

impl Subscription {
    /// Removes the handler.
    pub fn cancel(self) -> Result<()> {
        raw::events::unsubscribe(self.0)
    }

    /// Rests the handler (`false`) or arms it again, at any time and from any thread. While
    /// every handler of a kind rests, the server builds no such event, as if nobody listened.
    /// A resting handler still runs when another one of the kind is armed.
    pub fn set_armed(self, armed: bool) -> Result<()> {
        raw::events::set_armed(self.0, armed)
    }
}

impl<P: Send + 'static, M: Mode<P>, E: EventKind> On<'_, P, M, E> {
    /// Sets the priority ([`Priority`]); any `i32`.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Skips events a handler before cancelled.
    pub fn ignore_cancelled(mut self) -> Self {
        self.flags |= abi::events::subscribe_flag::IGNORE_CANCELLED;
        self
    }

    /// Lets the handler run while another call of this plugin runs on the same thread (an
    /// event fired by the plugin's own action). A serialized plugin's state is in use then:
    /// such a call is refused, so nested handlers of serialized plugins should not need it.
    pub fn nested(mut self) -> Self {
        self.flags |= abi::events::subscribe_flag::NESTED;
        self
    }

    /// Starts the handler at rest: the server builds no event for it until
    /// [`Subscription::set_armed`] arms it. A server before events 1.67 refuses such a handler.
    pub fn rested(mut self) -> Self {
        self.flags |= abi::events::subscribe_flag::RESTED;
        self
    }

    /// Adds flags of the ABI ([`abi::events::subscribe_flag`]).
    pub(crate) fn with_flags(mut self, flags: u32) -> Self {
        self.flags |= flags;
        self
    }

    /// Registers the handler. An error it returns is logged under the plugin's name; a panic
    /// cancels the event if it can be cancelled.
    pub fn handle<F>(self, handler: F) -> Result<Subscription>
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &mut E::Event<'_>) -> Result<()> + Send + Sync + 'static,
    {
        let user = Handover::new(handler);
        let spec = abi::events::SubscribeSpec {
            size: soulshale_abi::size_of::<abi::events::SubscribeSpec>(),
            kind: self.kind,
            priority: self.priority,
            flags: self.flags,
            run: run_event::<P, M, E, F>,
            drop: Some(drop_box::<F>),
            user: user.user(),
        };
        // SAFETY: the functions match `user`, which stays valid until the host drops it.
        user.settle(unsafe { raw::events::subscribe(&spec) })
            .map(Subscription)
    }
}

unsafe extern "C" fn run_event<P, M, E, F>(
    user: *mut c_void,
    ctx: abi::Ctx,
    header: *mut EventHeader,
) -> Status
where
    P: Send + 'static,
    M: Mode<P>,
    E: EventKind,
    F: Fn(M::This<'_>, &Ctx<'_>, &mut E::Event<'_>) -> Result<()> + Send + Sync + 'static,
{
    guard(|| {
        // SAFETY: the host passes the header of the record of the subscribed kind, valid and
        // exclusive for the call; `user` is the handler leaked in `handle`.
        let (handler, header) = unsafe { (&*user.cast::<F>(), header.as_mut()) };
        let Some(header) = header else {
            return status::INVALID_ARGUMENT;
        };
        let size = size_of::<<E::Event<'_> as Event<'_>>::Raw>();
        if (header.size as usize) < size {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: checked: the record is at least as large as the SDK's record of this kind;
        // the host lends it and what it points to for the call.
        let (raw, lent) = unsafe {
            (
                &mut *std::ptr::from_mut(header).cast::<<E::Event<'_> as Event<'_>>::Raw>(),
                crate::event::Lent::new(),
            )
        };
        let mut event = <E::Event<'_> as Event<'_>>::wrap(raw, lent);
        if !E::accepts(&event) {
            return status::OK;
        }
        let ctx = Ctx::new(ctx);
        report(
            "an event handler",
            M::with(|this| handler(this, &ctx, &mut event)),
        )
    })
}

/// How a permission node defaults when no provider decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDefault {
    /// Nobody.
    False,
    /// Everybody.
    True,
    /// Operators.
    Op,
    /// Everybody but operators.
    NotOp,
}

impl PermissionDefault {
    fn to_raw(self) -> u32 {
        use abi::commands::permission_default as d;
        match self {
            PermissionDefault::False => d::FALSE,
            PermissionDefault::True => d::TRUE,
            PermissionDefault::Op => d::OP,
            PermissionDefault::NotOp => d::NOT_OP,
        }
    }
}
