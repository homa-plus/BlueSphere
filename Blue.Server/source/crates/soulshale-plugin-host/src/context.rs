//! The context a callback gets: what it may touch, and the checks that a context pointer a
//! plugin passes back belongs to a callback of this thread that still runs.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_abi as abi;

use crate::crash::Tag;
use crate::{GlobalWorlds, Plugin};

/// What a callback may touch: when the call runs on a world's owner, that world; when it runs
/// on the global owner, every loaded world.
pub(crate) struct CallCtx<'w, 'p> {
    pub(crate) world: Option<&'w mut dyn crate::api::World>,
    /// Every loaded world, for a callback of the global owner.
    pub(crate) worlds: Option<&'w mut dyn GlobalWorlds>,
    exclusive: bool,
    pub(crate) allow_transfer: bool,
    /// The worlds this callback wrote into through a handover: its reads of their players then
    /// go to their owners too, so it reads its own writes.
    handed: Handed,
    /// Whether this is a call through a thread's context outside every callback
    /// ([`thread_ctx`]).
    pub(crate) thread: bool,
    /// The plugin called.
    pub(crate) plugin: &'p Plugin,
    /// The callback on this thread, for the writes it queues ([`calling_callback`]).
    serial: u64,
}

impl<'w, 'p> CallCtx<'w, 'p> {
    /// The context of a callback on `world`, which has what plugins wrote before it.
    pub(crate) fn new(
        mut world: Option<&'w mut dyn crate::api::World>,
        plugin: &'p Plugin,
    ) -> Self {
        if let Some(world) = world.as_deref_mut() {
            world.apply_waiting();
        }
        CallCtx {
            world,
            worlds: None,
            exclusive: false,
            allow_transfer: false,
            handed: Handed(0),
            thread: false,
            plugin,
            serial: next_serial(),
        }
    }

    /// The context of one host call through a thread's context ([`thread_ctx`]): no world, so
    /// the host gate hands every owner-bound call to the subject's owner.
    pub(crate) fn thread(plugin: &'p Plugin) -> Self {
        let mut ctx = CallCtx::new(None, plugin);
        ctx.thread = true;
        ctx
    }

    /// The number of this callback on its thread.
    pub(crate) fn serial(&self) -> u64 {
        self.serial
    }

    /// Records that this callback wrote into world `index` through a handover.
    pub(crate) fn hand_into(&mut self, index: u32) {
        self.handed.0 |= Handed::bit(index);
    }

    /// The worlds this callback wrote into through a handover.
    pub(crate) fn handed_worlds(&self) -> Handed {
        self.handed
    }

    /// A context of the global owner, with every loaded world.
    pub(crate) fn global(worlds: &'w mut dyn GlobalWorlds, plugin: &'p Plugin) -> Self {
        CallCtx {
            world: None,
            worlds: Some(worlds),
            exclusive: true,
            allow_transfer: false,
            handed: Handed(0),
            thread: false,
            plugin,
            serial: next_serial(),
        }
    }

    /// Runs `f` with the context of a plugin's `enable` or `disable`: the exclusive owner with
    /// every world for plugins that ask for it, the global owner without worlds otherwise. Its
    /// thread may have worlds all the same (lent for the other plugins): they are open for the
    /// calls of the plugin and of its own threads, which its `disable` may wait for.
    pub(crate) fn lifecycle(
        worlds: &mut dyn GlobalWorlds,
        plugin: &Plugin,
        f: &mut dyn FnMut(&mut CallCtx<'_, '_>),
    ) {
        // On the heap: a plugin that keeps the pointer past the call never finds a later
        // callback's context (on the stack) at its address.
        if plugin.info.exclusive_lifecycle() {
            f(&mut Box::new(CallCtx::global(worlds, plugin)));
        } else {
            worlds.open(&mut || f(&mut Box::new(CallCtx::new(None, plugin))));
        }
    }

    pub(crate) fn event(worlds: &'w mut dyn GlobalWorlds, plugin: &'p Plugin) -> Self {
        let mut ctx = Self::global(worlds, plugin);
        ctx.exclusive = false;
        ctx
    }

    /// The context of a function of `plugin` called from the callback of this one: it owns what
    /// this one owns, which is borrowed meanwhile.
    pub(crate) fn nested<'s>(&'s mut self, plugin: &'s Plugin) -> CallCtx<'s, 's> {
        match self.worlds.as_deref_mut() {
            Some(worlds) => CallCtx::event(worlds, plugin),
            None => CallCtx::new(reborrow(&mut self.world), plugin),
        }
    }

    pub(crate) fn exclusive(&mut self) -> crate::api::Result<&mut (dyn GlobalWorlds + 'w)> {
        if !self.exclusive || self.world.is_some() || IN_USE.with_borrow(|held| held.len() != 1) {
            return Err(crate::api::Error::wrong_owner());
        }
        self.worlds
            .as_deref_mut()
            .ok_or_else(crate::api::Error::wrong_owner)
    }

    /// The pointer handed to the plugin; valid until `self` is dropped, which host functions
    /// check ([`ctx`]).
    pub(crate) fn as_raw(&mut self) -> *mut abi::Context {
        let raw = std::ptr::from_mut(self);
        let world = self.world.as_deref().map(crate::api::Owned::handle);
        LIVE.with_borrow_mut(|live| live.push((raw.cast(), world)));
        raw.cast()
    }
}

impl Drop for CallCtx<'_, '_> {
    fn drop(&mut self) {
        let addr = std::ptr::from_mut(self).addr();
        LIVE.with_borrow_mut(|live| {
            if let Some(i) = live.iter().rposition(|&(a, _)| a.addr() == addr) {
                live.swap_remove(i);
            }
        });
    }
}

/// Worlds a callback wrote into through a handover, one bit per world index (the last bit
/// for every index from 63 on).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Handed(u64);

impl Handed {
    fn bit(index: u32) -> u64 {
        1 << index.min(63)
    }

    /// Whether world `index` is one of them.
    pub(crate) fn contains(self, index: u32) -> bool {
        self.0 & Handed::bit(index) != 0
    }
}

/// What a call into a plugin holds while it waits for the plugin's lock ([`Plugin::call_in`]):
/// nothing, or the context the call gets, whose worlds the wait lends to the threads that wait
/// for them.
///
/// [`Plugin::call_in`]: crate::Plugin::call_in
pub(crate) trait Held {
    /// Runs `wait` while this thread holds what `self` has.
    fn hold(&mut self, wait: &mut dyn FnMut());

    /// The address of the context, for [`forget_live`].
    fn live(&self) -> Option<usize> {
        None
    }
}

/// Forgets the context at `addr` on this thread: a call handed to it (the holder of a
/// plugin's lock) made it live here, and it ends on the thread that made it.
pub(crate) fn forget_live(addr: Option<usize>) {
    let Some(addr) = addr else {
        return;
    };
    LIVE.with_borrow_mut(|live| {
        if let Some(i) = live.iter().rposition(|&(a, _)| a.addr() == addr) {
            live.swap_remove(i);
        }
    });
}

/// Runs `f`, a call another thread handed to this one, with that thread's context at `raw`
/// (null for none), whose callback has `world`: it is this thread's meanwhile.
pub(crate) fn live_here<R>(
    raw: *mut abi::Context,
    world: Option<abi::WorldHandle>,
    f: impl FnOnce() -> R,
) -> R {
    struct Forget(Option<usize>);
    impl Drop for Forget {
        fn drop(&mut self) {
            forget_live(self.0);
        }
    }
    let addr = (!raw.is_null()).then(|| raw.addr());
    if addr.is_some() {
        LIVE.with_borrow_mut(|live| live.push((raw, world)));
    }
    let _forget = Forget(addr);
    f()
}

impl Held for () {
    fn hold(&mut self, wait: &mut dyn FnMut()) {
        wait();
    }
}

impl Held for &mut CallCtx<'_, '_> {
    fn hold(&mut self, wait: &mut dyn FnMut()) {
        if let Some(worlds) = self.worlds.as_deref_mut() {
            return worlds.hold(wait);
        }
        let inner = crate::Inner::resolve(self.plugin.abi_id).map(|(inner, _)| inner);
        let handover = inner.as_ref().and_then(|i| i.server()?.handover());
        match (self.world.as_deref_mut(), handover) {
            (Some(world), Some(handover)) => handover.hold(world, wait),
            _ => wait(),
        }
    }

    fn live(&self) -> Option<usize> {
        Some(std::ptr::from_ref::<CallCtx<'_, '_>>(&**self).addr())
    }
}

/// A thread's context for plugin code outside every callback ([`thread_ctx`]): only the
/// plugin it names. Each host call through it runs with a [`CallCtx::thread`] of its own.
struct ThreadCtx {
    plugin: Arc<Plugin>,
}

/// The context of plugin code that runs on this thread outside every callback
/// ([`abi::scheduler::Scheduler::thread_ctx`]); it lives until the thread ends.
pub(crate) fn thread_ctx(plugin: &Arc<Plugin>) -> *mut abi::Context {
    THREAD_CTXS.with_borrow_mut(|ctxs| {
        if !ctxs.iter().any(|c| c.plugin.abi_id == plugin.abi_id) {
            plugin.threads.store(true, Ordering::Relaxed);
            ctxs.push(Box::new(ThreadCtx {
                plugin: Arc::clone(plugin),
            }));
        }
        let found = ctxs
            .iter()
            .find(|c| c.plugin.abi_id == plugin.abi_id)
            .map_or(std::ptr::null(), |c| std::ptr::from_ref::<ThreadCtx>(c));
        found.cast::<abi::Context>().cast_mut()
    })
}

/// The plugin of a context [`thread_ctx`] gave this thread; `None` for any other pointer.
pub(crate) fn thread_plugin(raw: *mut abi::Context) -> Option<Arc<Plugin>> {
    THREAD_CTXS.with_borrow(|ctxs| {
        ctxs.iter()
            .find(|c| std::ptr::from_ref::<ThreadCtx>(c).addr() == raw.addr())
            .map(|c| Arc::clone(&c.plugin))
    })
}

thread_local! {
    /// The contexts handed to callbacks of this thread that are still running ([`ctx`]), each
    /// with its world.
    static LIVE: RefCell<Vec<(*mut abi::Context, Option<abi::WorldHandle>)>> =
        const { RefCell::new(Vec::new()) };
    /// The contexts host functions of this thread hold right now ([`ctx`]), with the plugin
    /// and the callback each belongs to.
    static IN_USE: RefCell<Vec<(usize, Option<Caller>)>> = const { RefCell::new(Vec::new()) };
    /// The caller of the host call this thread makes through its own context
    /// ([`calling_from_thread`]), as `IN_USE` has a callback's.
    static THREAD_CALLER: std::cell::Cell<Option<Caller>> =
        const { std::cell::Cell::new(None) };
    /// The contexts of this thread outside every callback ([`thread_ctx`]), one per plugin.
    #[allow(clippy::vec_box, reason = "plugins hold their addresses, which must not move")]
    static THREAD_CTXS: RefCell<Vec<Box<ThreadCtx>>> = const { RefCell::new(Vec::new()) };
    /// The serial of this thread's last callback context.
    static SERIAL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn next_serial() -> u64 {
    SERIAL.with(|s| {
        let next = s.get().wrapping_add(1);
        s.set(next);
        next
    })
}

/// The world of the innermost callback running on this thread; `None` outside every callback
/// and for one without a world of its own.
pub(crate) fn callback_world() -> Option<abi::WorldHandle> {
    LIVE.with_borrow(|live| live.last().and_then(|&(_, world)| world))
}

/// The plugin whose context the innermost host function of this thread holds: the caller of
/// an owner-bound function.
pub(crate) fn calling_plugin() -> Option<abi::PluginId> {
    calling_callback().map(|caller| caller.plugin)
}

/// Who calls a host function. It travels with a write that waits for its world
/// ([`crate::api::write_behind`]), which runs when no callback of the plugin does.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caller {
    pub(crate) plugin: abi::PluginId,
    /// The callback that made the call.
    pub(crate) callback: u64,
    /// The build of the plugin.
    pub(crate) tag: &'static Tag,
    /// For a queued write: how often the build had stopped when it was made.
    queued: Option<u32>,
}

impl Caller {
    pub(crate) fn of(plugin: &Plugin, callback: u64) -> Caller {
        Caller {
            plugin: plugin.abi_id,
            callback,
            tag: plugin.tag,
            queued: None,
        }
    }

    /// The caller of the write it queues now.
    pub(crate) fn queued(mut self) -> Caller {
        self.queued = self.queued.or_else(|| Some(self.tag.stops()));
        self
    }

    /// Whether this is a queued write's.
    pub(crate) fn is_queued(&self) -> bool {
        self.queued.is_some()
    }

    /// Whether the build stopped after it queued this write.
    pub(crate) fn stopped_since(&self) -> bool {
        self.queued.is_some_and(|stops| stops != self.tag.stops())
    }
}

/// The caller of the innermost host function of this thread.
pub(crate) fn calling_callback() -> Option<Caller> {
    IN_USE
        .with_borrow(|held| held.last().and_then(|&(_, caller)| caller))
        .or_else(|| THREAD_CALLER.get())
}

/// Runs `f`, a host call through a thread's context ([`thread_ctx`]), with its plugin as the
/// caller: the persistent data it reads by key, or a write it queues, asks for it.
pub(crate) fn calling_from_thread<R>(
    plugin: &Plugin,
    f: impl FnOnce(&mut CallCtx<'_, '_>) -> R,
) -> R {
    struct Restore(Option<Caller>);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREAD_CALLER.set(self.0);
        }
    }
    let mut ctx = CallCtx::thread(plugin);
    let _restore = Restore(THREAD_CALLER.replace(Some(Caller::of(plugin, ctx.serial))));
    f(&mut ctx)
}

/// A queued write runs for the plugin and callback that made it: the host functions it calls
/// see them as their caller.
pub(crate) struct Calling(());

impl Calling {
    pub(crate) fn new(caller: Option<Caller>) -> Calling {
        // Address 0 is no context, so `ctx` never takes it for one.
        IN_USE.with_borrow_mut(|held| held.push((0, caller)));
        Calling(())
    }
}

impl Drop for Calling {
    fn drop(&mut self) {
        IN_USE.with_borrow_mut(|held| {
            if let Some(i) = held.iter().rposition(|&(a, _)| a == 0) {
                held.remove(i);
            }
        });
    }
}

/// A context a host function holds; [`ctx`] refuses it to others until dropped. The worlds
/// this thread opened for the callback are its own meanwhile ([`soulshale_handover::back`]).
pub(crate) struct CtxRef<'a> {
    ctx: &'a mut CallCtx<'a, 'a>,
    _back: soulshale_handover::Back,
}

impl<'a> std::ops::Deref for CtxRef<'a> {
    type Target = CallCtx<'a, 'a>;

    fn deref(&self) -> &Self::Target {
        self.ctx
    }
}

impl std::ops::DerefMut for CtxRef<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.ctx
    }
}

impl Drop for CtxRef<'_> {
    fn drop(&mut self) {
        let addr = std::ptr::from_mut(&mut *self.ctx).addr();
        IN_USE.with_borrow_mut(|held| {
            if let Some(i) = held.iter().rposition(|&(a, _)| a == addr) {
                held.remove(i);
            }
        });
    }
}

/// The context of the current callback; `None` for null and for a context a host function
/// of this thread holds already (an outer call's context used inside a nested handler, see
/// [`abi::subscribe_flag::NESTED`]): that would be a second mutable borrow of its world.
///
/// # Safety
///
/// `raw` must be null or come from [`CallCtx::as_raw`] of a context that is still borrowed by
/// a running callback of this thread.
pub(crate) unsafe fn ctx<'a>(raw: *mut abi::Context) -> Option<CtxRef<'a>> {
    let addr = raw.addr();
    if raw.is_null()
        || !LIVE.with_borrow(|live| live.iter().any(|&(a, _)| a.addr() == addr))
        || IN_USE.with_borrow(|held| held.iter().any(|&(a, _)| a == addr))
    {
        return None;
    }
    // SAFETY: guaranteed by the caller; no host function of this thread holds it.
    let ctx = unsafe { raw.cast::<CallCtx<'a, 'a>>().as_mut() }?;
    IN_USE.with_borrow_mut(|held| held.push((addr, Some(Caller::of(ctx.plugin, ctx.serial)))));
    let back = soulshale_handover::back();
    if back.was_taken()
        && let Some(world) = ctx.world.as_deref_mut()
    {
        // What the plugin's threads wrote there while its handler ran: made already on Paper.
        world.apply_waiting();
    }
    Some(CtxRef { ctx, _back: back })
}

/// Visits the contexts of the callbacks that run on this thread, the innermost first, for a
/// read through the thread's own context: a plugin's callback asked another plugin through a
/// host call without a context (a protection question in a damage event), and that one reads.
/// A context a host function holds is left out, its worlds are in use. The reads count as the
/// thread's own caller's.
pub(crate) fn visit_enclosing(visitor: &mut dyn FnMut(&mut CallCtx<'_, '_>)) {
    let live = LIVE.with_borrow(|live| live.iter().rev().map(|&(raw, _)| raw).collect::<Vec<_>>());
    for raw in live {
        // Refused for a context a host function holds: the next one is asked.
        let _ = crate::api::with_context(raw, |ctx| {
            let _calling = Calling::new(THREAD_CALLER.get());
            visitor(ctx);
            Ok(())
        });
    }
}

/// Runs a plugin's callback `call` with the context's pointer. A callback that owns its worlds
/// (a command, a scheduled task, a plugin's enable or disable, an event handler) gets them
/// open: while the plugin runs its own code outside host calls (a Java plugin waiting for its own
/// threads to end), a thread that waits for one of these worlds takes it for its call instead of
/// waiting for this one ([`soulshale_handover::away`]). Inside a host call
/// ([`soulshale_handover::nested`]: the event of an entity a command spawns) that call is a step
/// of its world: they open as an event handler's ([`open_event`]).
pub(crate) fn open_call(
    ctx: &mut CallCtx<'_, '_>,
    call: impl FnOnce(*mut abi::Context) -> abi::Status,
) -> abi::Status {
    let inner = crate::Inner::resolve(ctx.plugin.abi_id).map(|(inner, _)| inner);
    if soulshale_handover::nested() {
        return soulshale_handover::as_event(|| open_call_on(inner.as_deref(), ctx, call));
    }
    open_call_on(inner.as_deref(), ctx, call)
}

/// [`open_call`] of an event handler of the host `inner`, whose world a step may hold: a taker
/// reads there only what the step has not taken out of it, and its writes wait
/// ([`soulshale_handover::in_event_world`]). Only a plugin with threads of its own gets its worlds
/// opened, no other thread waits for one while the handler waits for that thread.
pub(crate) fn open_event(
    inner: &crate::Inner,
    ctx: &mut CallCtx<'_, '_>,
    call: impl FnOnce(*mut abi::Context) -> abi::Status,
) -> abi::Status {
    if !ctx.plugin.threads.load(Ordering::Relaxed) {
        return call(ctx.as_raw());
    }
    soulshale_handover::as_event(|| open_call_on(Some(inner), ctx, call))
}

fn open_call_on(
    inner: Option<&crate::Inner>,
    ctx: &mut CallCtx<'_, '_>,
    call: impl FnOnce(*mut abi::Context) -> abi::Status,
) -> abi::Status {
    let raw = ctx.as_raw();
    let mut call = Some(call);
    let mut out = None;
    let mut run = || {
        if let Some(call) = call.take() {
            out = Some(soulshale_handover::away(|| call(raw)));
        }
    };
    let handover = inner.and_then(|i| i.server()?.handover());
    match (
        ctx.worlds.as_deref_mut(),
        ctx.world.as_deref_mut(),
        handover,
    ) {
        (Some(worlds), _, _) => worlds.open(&mut run),
        (None, Some(world), Some(handover)) => handover.open(world, &mut run),
        _ => run(),
    }
    // `open` runs its callback once.
    out.unwrap_or(abi::status::PANICKED)
}

/// Reborrows an optional world for one call.
pub(crate) fn reborrow<'s>(
    world: &'s mut Option<&mut dyn crate::api::World>,
) -> Option<&'s mut dyn crate::api::World> {
    match world {
        Some(w) => Some(&mut **w),
        None => None,
    }
}

/// Access to the other, idle worlds during the server's input phase.
pub trait PlayerWorlds {
    /// Visits the idle world holding a player or serving a world read. `write`: the visitor
    /// changes that world. The visitor gets whether its call may fire events there (a write, or
    /// a read of the whole world, which loads chunks): this thread then holds the other idle
    /// worlds, so the plugin calls of those events reach them.
    fn visit(
        &mut self,
        subject: &crate::api::Subject,
        write: bool,
        visitor: &mut dyn FnMut(&mut dyn crate::api::World, bool),
    );

    /// Whether world `index` is one of these: [`Self::visit`] asked it already.
    fn has(&self, _index: u32) -> bool {
        false
    }
}

thread_local! {
    static PEERS: RefCell<*mut ()> = const { RefCell::new(std::ptr::null_mut()) };
}

/// Lends only the other worlds for the duration of a synchronous call. The game
/// hooks run deep inside packet handling and cannot carry the server's borrows.
pub fn with_player_worlds<R>(mut peers: &mut dyn PlayerWorlds, f: impl FnOnce() -> R) -> R {
    struct Restore(*mut ());
    impl Drop for Restore {
        fn drop(&mut self) {
            PEERS.replace(self.0);
        }
    }
    let _restore = Restore(PEERS.replace(std::ptr::from_mut(&mut peers).cast()));
    f()
}

/// Whether world `index` is one of the other worlds lent to this thread's input phase
/// ([`with_player_worlds`]), which [`visit_peer`] asks.
pub(crate) fn peer_has(index: u32) -> bool {
    with_peers(|peers| peers.has(index)).unwrap_or(false)
}

pub(crate) fn visit_peer(
    subject: &crate::api::Subject,
    write: bool,
    visitor: &mut dyn FnMut(&mut dyn crate::api::World, bool),
) {
    with_peers(|peers| peers.visit(subject, write, visitor));
}

/// Runs `f` with the other worlds lent to this thread ([`with_player_worlds`]); None without
/// them or while a call on them runs.
fn with_peers<R>(f: impl FnOnce(&mut dyn PlayerWorlds) -> R) -> Option<R> {
    PEERS.with(|cell| {
        let slot = cell.try_borrow_mut().ok()?;
        if slot.is_null() {
            return None;
        }
        // SAFETY: with_player_worlds installs the address of its live local
        // reference on this thread only and restores it even on unwind.
        // The mutable borrow of the slot excludes reentrant access.
        let peers = unsafe { &mut *slot.cast::<&mut dyn PlayerWorlds>() };
        Some(f(&mut **peers))
    })
}
