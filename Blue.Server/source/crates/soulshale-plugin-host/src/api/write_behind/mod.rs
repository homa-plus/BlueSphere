//! W, write-behind: the writes a plugin makes to its own world inside a hook that lends the
//! world read-only (`docs/architecture/plugin-world-access.md`, "W").
//!
//! Each world owns one [`WriteBehind`] (the bridge keeps it in the world's slot). A `[write]`
//! call the hook's view cannot make at once is queued there with its arguments copied
//! ([`keep`]) and answered at once; the world applies the queue at its next apply point, where
//! its owner holds the whole world again and no borrow of the step is alive ([`WriteBehind::apply`]).
//! Until then reads of the same world see the queued writes ([`overlay`]).
//!
//! A taking write (an entity removed, an inventory slot replaced) records what it takes
//! ([`Take`]) and that subject's stamp when it is called; when the rest of the step changed the
//! subject before the apply point, the write fails with an error line naming the plugin, and so
//! does what of the same callback could hand out the taken things again: for slots the writes that
//! move the same items ([`refused`]), for an entity whose loot is not known every later write. A
//! plugin never hands out something for a
//! subject the game consumed first. What a player uses of an item is no such change ([`used`]), nor
//! is the durability an item loses in the event a handler writes its slot in ([`worn`]). After the
//! removal of an entity the game took out itself, only what would copy what the game made of it is
//! dropped, whether the callback wrote it before or after the removal ([`gone`]).

mod gone;
pub mod keep;
pub mod overlay;
mod refused;
mod used;
mod worn;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_abi::{self as abi, BlockPos, Uuid, WorldHandle};

use super::{Result, Subject, World};
use crate::context::Caller;
use crate::lockcheck::CheckedMutex;
use gone::{Taken, TooLate};
use keep::CallArgs;
use refused::Moved;

pub use gone::{Carried, Copies, Remains};
pub use overlay::{Aspect, Seen};
pub use worn::Wearing;

/// A queued write: the bridge's write function with its own copies of the arguments. It lends
/// them to each run, so a write a world could not make (`WRONG_OWNER`) runs again later.
pub type QueuedWrite = Box<dyn FnMut(&mut dyn World) -> Result<()> + Send>;

/// A write as a world runs it: a [`QueuedWrite`], or the one a host call is about to make.
pub type WriteCall<'a> = dyn FnMut(&mut dyn World) -> Result<()> + 'a;

/// What a taking write takes, checked when it is applied ([`super::Owned::stamp`]).
#[derive(Clone, Debug)]
pub enum Take {
    /// An entity, by its identity and generation.
    Entity(Uuid),
    /// A named slot of an entity's inventory.
    Slot(Uuid, String),
    /// `count` slots of a holder from `first`.
    Slots(abi::inventories::Holder, u32, u32),
    /// A block.
    Block(WorldHandle, BlockPos),
}

/// One queued write.
struct Write {
    /// Its place in the order of the world's writes.
    seq: u64,
    /// What it writes to.
    subject: Subject,
    /// The plugin and the callback that made it: a failed take drops others of the callback
    /// ([`TooLate`]).
    caller: Option<Caller>,
    /// Whether the callback was a command that ran for a child plugin ([`super::run_sandboxed`]):
    /// so do the commands other plugins run in the write's events.
    sandboxed: bool,
    /// The type of the host call that made it, for its error line ([`call_name`]).
    call: &'static str,
    /// What it takes, as it was when the plugin made the write.
    take: Option<Taken>,
    /// What it changes, with the stamp each had when the plugin made the write (`None` when a
    /// queued write changed it before, or the world cannot tell): the game changing one later in
    /// its step wins, as it would after the write on Paper.
    guard: Vec<(Aspect, Option<u64>)>,
    /// The slots of `guard` whose player was using an item ([`used`]).
    used: Vec<used::Used>,
    /// Further stamps of slots it changes that are no game change ([`worn`]).
    worn: Vec<(Aspect, u64)>,
    apply: QueuedWrite,
}

impl Write {
    /// The plugin that made it; 0 for none.
    fn plugin(&self) -> abi::PluginId {
        self.caller.map_or(0, |caller| caller.plugin)
    }

    /// The callback that made it.
    fn callback(&self) -> u64 {
        self.caller.map_or(0, |caller| caller.callback)
    }

    /// Whose slots it changes; `None` when it changes none.
    fn slots_of(&self) -> Option<SlotsOf> {
        let slot = |(a, _): &(Aspect, _)| matches!(a, Aspect::Slot(..) | Aspect::HolderSlot(..));
        SlotsOf::of(&self.subject).filter(|_| self.guard.iter().any(slot))
    }
}

/// The queue and its overlay, under the lock of [`WriteBehind`].
#[derive(Default)]
struct PluginWrites {
    writes: Vec<Write>,
    overlay: overlay::Overlay,
    /// Entities a queued spawn adds: writes to them wait for the spawn.
    drafts: rustc_hash::FxHashSet<u128>,
    /// What holds the slots the writes that wait change ([`WriteBehind::slots_wait`]).
    slots: rustc_hash::FxHashSet<SlotsOf>,
    /// The callbacks whose take came too late, while writes wait.
    too_late: TooLate,
    /// Whether a write that waits may take an entity with what it carried
    /// ([`WriteBehind::holds_back`]): only then the writes are searched for it.
    carries: bool,
    /// The players that use an item now ([`WriteBehind::begin_use`]).
    using: rustc_hash::FxHashSet<u128>,
    /// The item losing durability in the event that runs now.
    wearing: Option<Wearing>,
    /// The order number of the next write.
    next: u64,
}

impl PluginWrites {
    /// No write waits any more.
    fn settled(&mut self) {
        self.overlay.clear();
        self.drafts.clear();
        self.slots.clear();
        self.too_late.clear();
        self.carries = false;
    }
}

/// An entity or a block of the queue's world with item slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SlotsOf {
    Entity(u128),
    Block(i32, i32, i32),
}

impl SlotsOf {
    fn of(subject: &Subject) -> Option<SlotsOf> {
        match subject {
            Subject::Entity(e) => Some(SlotsOf::Entity(e.to_u128())),
            Subject::Block(_, p) => Some(SlotsOf::Block(p.x, p.y, p.z)),
            _ => None,
        }
    }
}

/// One world's plugin writes waiting for its next apply point. The world owns it; any thread
/// that holds the world (its owner, or a caller the owner lends it to) queues into it.
pub struct WriteBehind {
    /// Whether a write waits: what reads check before they look at the overlay.
    pending: AtomicBool,
    /// The world's flag of due apply points, set with each queued write.
    due: Arc<AtomicBool>,
    queue: CheckedMutex<PluginWrites>,
}

impl WriteBehind {
    /// The queue of a world whose apply points check `due`.
    pub fn new(due: Arc<AtomicBool>) -> WriteBehind {
        WriteBehind {
            pending: AtomicBool::new(false),
            due,
            queue: CheckedMutex::new("the plugin writes of a world", PluginWrites::default()),
        }
    }
}

impl std::fmt::Debug for WriteBehind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteBehind")
            .field("pending", &self.is_pending())
            .finish_non_exhaustive()
    }
}

/// At most this many rounds per apply point: writes that events of applied writes queue again
/// apply in the next round; a plugin that answers every write with another one stops here.
const MAX_ROUNDS: usize = 64;

impl WriteBehind {
    /// Whether writes wait for the apply point.
    pub fn is_pending(&self) -> bool {
        self.pending.load(Ordering::Relaxed)
    }

    /// Whether a write to the entity waits.
    pub fn waits_for(&self, entity: u128) -> bool {
        self.is_pending()
            && self
                .lock()
                .writes
                .iter()
                .any(|w| matches!(w.subject, Subject::Entity(e) if e.to_u128() == entity))
    }

    /// Whether a write waits that moves what the player `subject` carries: its slots, its cursor,
    /// or its saved data that replaces them all. A menu that opens or closes before it would give
    /// back what that write moves, so the items would exist twice.
    pub fn moves_items(&self, subject: &Subject) -> bool {
        let Subject::Entity(player) = subject else {
            return false;
        };
        self.is_pending()
            && self.lock().writes.iter().any(|w| {
                matches!(w.subject, Subject::Entity(e) if e.to_u128() == player.to_u128())
                    && (call_name(w.call) == "players::load_data"
                        || call_name(w.call).starts_with("inventories::"))
            })
    }

    /// Whether a write that waits has to apply before the write `call` to `subject`, which a
    /// command could make at once: one that moves what a player carries ([`Self::moves_items`]), and
    /// an explosion, which breaks and hurts what is there. Menus open and close at once all the same.
    pub(crate) fn comes_first(&self, subject: &Subject, call: &'static str) -> bool {
        self.is_pending()
            && (self.moves_items(subject)
                || (!call_name(call).contains("menu")
                    && self
                        .lock()
                        .writes
                        .iter()
                        .any(|w| call_name(w.call) == "worlds::explode")))
    }

    /// Whether a write to slots of `subject` waits.
    pub(crate) fn slots_wait(&self, subject: &Subject) -> bool {
        self.is_pending() && SlotsOf::of(subject).is_some_and(|of| self.lock().slots.contains(&of))
    }

    /// Whether a write to slots of the block at (`x`, `y`, `z`) waits.
    pub fn block_slots_wait(&self, x: i32, y: i32, z: i32) -> bool {
        self.is_pending() && self.lock().slots.contains(&SlotsOf::Block(x, y, z))
    }

    fn lock(&self) -> crate::lockcheck::CheckedMutexGuard<'_, PluginWrites> {
        self.queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues a write of the calling plugin's running callback. `take` is checked against
    /// its stamp when it applies; `seen` is what reads of the world see until then.
    pub fn push(
        &self,
        subject: Subject,
        take: Option<(Take, u64)>,
        seen: Vec<(Aspect, Seen)>,
        apply: QueuedWrite,
    ) {
        let take = take.map(|(take, stamp)| Taken {
            take,
            stamp: Some(stamp),
            carried: None,
            parts: Vec::new(),
            moved: None,
        });
        self.push_guarded("", subject, take, (Vec::new(), Vec::new()), seen, apply);
    }

    fn push_guarded(
        &self,
        call: &'static str,
        subject: Subject,
        take: Option<Taken>,
        (guard, used): (Vec<(Aspect, Option<u64>)>, Vec<used::Used>),
        seen: Vec<(Aspect, Seen)>,
        apply: QueuedWrite,
    ) {
        self.add(
            Write {
                seq: 0,
                subject,
                caller: crate::context::calling_callback().map(Caller::queued),
                sandboxed: super::runs_sandboxed(),
                call,
                take,
                guard,
                used,
                worn: Vec::new(),
                apply,
            },
            seen,
        );
    }

    /// Queues a write the calling context's view of its own world, `world`, cannot make now (it
    /// answered `WRONG_OWNER`). A write that changes nothing (each aspect it changes has its
    /// value already, in the world or by a queued write) is not queued, as on Paper it changes
    /// nothing (but the slot of an item that loses durability now, [`worn`]). Else it is queued
    /// with the stamps of what it changes ([`Write::guard`]) and of what it takes, unless a queued
    /// write changed that already. `WRONG_OWNER` stays the answer
    /// when a take cannot be checked (the view cannot read it). `call` names the call in the
    /// error line of a write that fails ([`call_name`]).
    pub fn queue(
        &self,
        world: &dyn World,
        subject: Subject,
        call: &'static str,
        (take, seen, write): Queued,
    ) -> super::Result<()> {
        if self.removed_already(take.as_ref()) {
            return Ok(());
        }
        let mut unchanged = !seen.is_empty();
        let mut guard = Vec::with_capacity(seen.len());
        for (aspect, value) in &seen {
            let target = overlay::seen_stamp(world, value);
            // An aspect a queued write changed has that write's value, and no stamp of the
            // world's: that write's guard covers it.
            let (now, base) = if let Some(queued) =
                self.seen(aspect, |queued| overlay::seen_stamp(world, queued))
            {
                (queued, None)
            } else {
                let now = overlay::aspect_stamp(world, aspect);
                (now, now)
            };
            unchanged &= target.is_some() && now == target && !self.replaces_worn(aspect, now);
            // An entity the game moves after its removal is gone all the same: only its take
            // (another or no entity by then) stops a removal.
            if !matches!(value, Seen::Removed) {
                guard.push((aspect.clone(), base));
            }
        }
        if unchanged {
            return Ok(());
        }
        let take = match take {
            Some(take) if !self.is_draft(&subject) => {
                // Without a stamp a queued write before it took over the subject.
                let first = !self.changed(&take.aspect()) || gone::removal_waits(self, &take);
                let stamp = first
                    .then(|| world.stamp(&take).ok_or_else(super::Error::wrong_owner))
                    .transpose()?;
                if let Some(slots) = take.slots() {
                    if seen.is_empty() {
                        let base = |a: Aspect| {
                            let now = overlay::aspect_stamp(world, &a);
                            (a, now)
                        };
                        guard.extend(slots.map(base));
                    }
                    let moved = Moved::new(world, self, &guard, &seen);
                    Some(Taken {
                        take,
                        stamp,
                        carried: None,
                        parts: Vec::new(),
                        moved: Some(moved),
                    })
                } else {
                    stamp.map(|stamp| Taken::new(world, take, stamp))
                }
            }
            // A queued spawn adds the subject.
            _ => None,
        };
        let using = self.lock().using.clone();
        let used = used::slots(&using, world, &guard);
        self.push_guarded(call, subject, take, (guard, used), seen, write);
        Ok(())
    }

    /// What reads see of `aspect` until the queued writes apply; `None` when no queued write
    /// changed it.
    pub fn seen<R>(&self, aspect: &Aspect, f: impl FnOnce(&Seen) -> R) -> Option<R> {
        if !self.is_pending() {
            return None;
        }
        self.lock().overlay.get(aspect).map(f)
    }

    /// Notes an entity a queued spawn adds (its draft): writes to it wait for the spawn.
    pub fn add_draft(&self, entity: Uuid) {
        self.lock().drafts.insert(entity.to_u128());
    }

    /// Whether `subject` is an entity a queued spawn adds.
    pub fn is_draft(&self, subject: &super::Subject) -> bool {
        match subject {
            super::Subject::Entity(uuid) if self.is_pending() => {
                self.lock().drafts.contains(&uuid.to_u128())
            }
            _ => false,
        }
    }

    /// Whether a queued write already changed `aspect` (a later take of it is covered by that
    /// write's own check).
    pub fn changed(&self, aspect: &Aspect) -> bool {
        self.seen(aspect, |_| ()).is_some()
    }

    /// Applies the queued writes in the order the plugins made them, on `world`, which its
    /// owner lends writable: events the writes fire run there as their own events. On a world
    /// that is not `whole` (the level of a step, without the world's ports), a write it cannot
    /// make (`WRONG_OWNER`) stays queued with every write after them, in order, for an apply
    /// point with the whole world. So do the writes to `held`, an entity the step still holds
    /// out of the world (the player whose packets are handled), and every write after them.
    pub fn apply(&self, world: &mut dyn World, whole: bool, held: Option<u128>) {
        self.apply_for(world, whole, held, None);
    }

    /// Applies the queued writes on the view of an event that lends the inventory of `player`,
    /// whose packet is handled, when one of them changes its slots: before a plugin reads or
    /// writes them there, so no later write passes them. From the first write the view cannot make
    /// on, only the writes to the slots of `player` apply; the others stay queued in order. So does
    /// a write whose items another write of its callback, which the view cannot make, puts or takes
    /// elsewhere, with every write after it: the game could change that place before the other
    /// applies, and the items would be lost.
    pub fn apply_to_player(&self, world: &mut dyn World, player: Uuid) {
        if self.slots_wait(&Subject::Entity(player)) {
            self.apply_for(world, false, None, Some(player.to_u128()));
        }
    }

    fn apply_for(
        &self,
        world: &mut dyn World,
        whole: bool,
        held: Option<u128>,
        player: Option<u128>,
    ) {
        for _ in 0..MAX_ROUNDS {
            if !self.is_pending() {
                return;
            }
            // Reads during the writes (in the events they fire) read the world they change.
            let (writes, mut too_late) = {
                let mut queue = self.lock();
                self.pending.store(false, Ordering::Relaxed);
                (
                    std::mem::take(&mut queue.writes),
                    std::mem::take(&mut queue.too_late),
                )
            };
            let rest = self.apply_writes(writes, &mut too_late, world, whole, held, player);
            let stop = rest.is_some();
            let mut queue = self.lock();
            queue.too_late = too_late;
            if let Some(mut rest) = rest {
                rest.append(&mut queue.writes);
                queue.writes = rest;
            }
            // What reads see stays only for the writes that still wait.
            let queue = &mut *queue;
            if queue.writes.is_empty() {
                queue.settled();
            } else {
                let writes = &queue.writes;
                queue
                    .overlay
                    .retain(|seq| writes.binary_search_by_key(&seq, |w| w.seq).is_ok());
                queue.slots = writes.iter().filter_map(Write::slots_of).collect();
                self.pending.store(true, Ordering::Relaxed);
            }
            if stop {
                return;
            }
        }
        let mut queue = self.lock();
        let dropped = std::mem::take(&mut queue.writes).len();
        queue.settled();
        self.pending.store(false, Ordering::Relaxed);
        log::error!(
            "Plugins kept answering their own writes in events; {dropped} writes were dropped"
        );
    }

    /// Applies `writes` on `world`; the writes from the first one `world` cannot make on, when there
    /// is one, but with a `player` without the writes to its slots ([`Self::apply_to_player`]).
    fn apply_writes(
        &self,
        mut writes: Vec<Write>,
        too_late: &mut TooLate,
        world: &mut dyn World,
        whole: bool,
        held: Option<u128>,
        player: Option<u128>,
    ) -> Option<Vec<Write>> {
        let player = player.map(SlotsOf::Entity);
        let mut waiting: Vec<Write> = Vec::new();
        // What the writes applied so far changed: their own changes are no game change.
        let mut written = rustc_hash::FxHashSet::default();
        for taken in writes.iter_mut().filter_map(|w| w.take.as_mut()) {
            taken.settle(&*world, true);
        }
        let using = self.lock().using.clone();
        used::settle(&mut writes, &using, &*world);
        let split = player.and_then(|player| refused::first_split(&*world, &writes, player));
        too_late.note(&*world, &mut writes);
        let mut writes = writes.into_iter();
        while let Some(mut write) = writes.next() {
            if split.is_some_and(|split| write.seq >= split)
                || !waiting.is_empty() && write.slots_of() != player
            {
                waiting.push(write);
                continue;
            }
            if too_late.bars(&*world, &mut write) {
                continue;
            }
            if matches!(write.subject, Subject::Entity(e) if Some(e.to_u128()) == held) {
                return Some(kept(waiting, write, writes, &*world, &written));
            }
            if let Some(taken) = write
                .take
                .take_if(|t| t.moved.is_none() && !t.unchanged(&*world))
            {
                too_late.add(&*world, write.plugin(), write.callback(), taken);
                continue;
            }
            if let Some(aspect) = game_changed(&write, &*world, &written, &too_late.lost) {
                if write.moves_slots() {
                    too_late.refuse(&write, Some(aspect));
                    continue;
                }
                log::debug!(
                    "Plugin {}: the game changed {aspect:?} after the plugin's write in an event; \
                     the write was dropped, the game's change stays",
                    plugin_name(write.plugin())
                );
                too_late
                    .lost
                    .extend(write.guard.iter().map(|(a, _)| a.clone()));
                continue;
            }
            if write
                .take
                .as_ref()
                .is_none_or(|t| t.moved.is_some() && t.stamp.is_none())
                && let Some(other) = other_world(&*world, &write)
            {
                match self.hand_over(write, other) {
                    None => continue,
                    Some(kept) => write = kept,
                }
            }
            let result = {
                let _calling = crate::context::Calling::new(write.caller);
                super::run_sandboxed(write.sandboxed, || {
                    super::route::applied(world, &write.subject, &mut write.apply)
                })
            };
            match result {
                Ok(()) if write.was_seen() => {
                    written.extend(write.guard.iter().map(|(a, _)| a.clone()));
                }
                Ok(()) => {}
                Err(e) if e.code == abi::status::WRONG_OWNER && !whole => {
                    // Only a world with its ports makes it: it and every later write wait.
                    if player.is_none() || write.slots_of() == player {
                        return Some(kept(waiting, write, writes, &*world, &written));
                    }
                    waiting.push(write);
                }
                // On Paper a write to an entity that is gone changes only the object the plugin holds.
                Err(e) if e.code == abi::status::NOT_FOUND && gone(&*world, &write.subject) => {
                    log::debug!(
                        "Plugin {}: the entity of a write made in an event is gone; the write was \
                         dropped",
                        plugin_name(write.plugin())
                    );
                }
                // Another listener did not want it (the spawn of a copy): Paper prints nothing either.
                Err(e) if e.is_cancelled() => log::debug!(
                    "Plugin {}: a write made in an event ({}) was refused: {}",
                    plugin_name(write.plugin()),
                    call_name(write.call),
                    e.message()
                ),
                Err(e) => log::warn!(
                    "Plugin {}: a write made in an event ({}) failed at the end of the step: {}",
                    plugin_name(write.plugin()),
                    call_name(write.call),
                    e.message()
                ),
            }
        }
        (!waiting.is_empty()).then(|| restamped(waiting, &*world, &written))
    }

    /// Moves `write`, whose entity left for world `index` or was never here (a player whose menu
    /// shows a container of this world), to that world's queue with what reads see of it; the
    /// write back when that world is gone.
    fn hand_over(&self, write: Write, index: u32) -> Option<Write> {
        let Some((inner, _)) = crate::Inner::resolve_stopped(write.plugin()) else {
            return Some(write);
        };
        let seen = self.lock().overlay.of(write.seq);
        let mut moved = Some((write, seen));
        if let Some(handover) = inner.server().and_then(|server| server.handover()) {
            handover.writes_of(index, &mut |queue| {
                if let Some((write, seen)) = moved.take() {
                    queue.add(write, seen);
                }
            });
        }
        moved.map(|(write, _)| write)
    }

    /// Queues `write` behind the writes that wait here.
    fn add(&self, mut write: Write, seen: Vec<(Aspect, Seen)>) {
        let mut queue = self.lock();
        write.seq = queue.next;
        queue.next += 1;
        queue.carries |= write.take.as_ref().is_some_and(|t| t.carried.is_some());
        queue.slots.extend(write.slots_of());
        for (aspect, seen) in seen {
            queue.overlay.set(aspect, seen, write.seq);
        }
        queue.writes.push(write);
        self.pending.store(true, Ordering::Relaxed);
        self.due.store(true, Ordering::Relaxed);
    }
}

/// The other world that holds the entity `write` is for, when the server knows it (an online
/// player).
fn other_world(world: &dyn World, write: &Write) -> Option<u32> {
    let Subject::Entity(entity) = write.subject else {
        return None;
    };
    if world.owns(&write.subject) {
        return None;
    }
    let (inner, _) = crate::Inner::resolve_stopped(write.plugin())?;
    let index = inner.server()?.handover()?.entity_world(entity.to_u128())?;
    (index != world.handle().index).then_some(index)
}

/// Whether `subject` is an entity that is in no world any more: removed or unloaded, or a player
/// that quit. A player in another world, or on its way there, is not gone.
fn gone(world: &dyn World, subject: &Subject) -> bool {
    if !matches!(subject, Subject::Entity(_)) || world.owns(subject) {
        return false;
    }
    let mut elsewhere = false;
    world.last_tick(subject, &mut |_| elsewhere = true);
    !elsewhere
}

/// The writes that wait: those `before` the first one that keeps the others back, and all from it
/// on.
fn kept(
    mut before: Vec<Write>,
    first: Write,
    rest: impl Iterator<Item = Write>,
    world: &dyn World,
    written: &rustc_hash::FxHashSet<Aspect>,
) -> Vec<Write> {
    before.push(first);
    before.extend(rest);
    restamped(before, world, written)
}

/// The writes `kept`, which wait on. What the applied writes changed (`written`) is their own
/// change, not the game's: the waiting writes take it as their stamp.
fn restamped(
    mut kept: Vec<Write>,
    world: &dyn World,
    written: &rustc_hash::FxHashSet<Aspect>,
) -> Vec<Write> {
    if !written.is_empty() {
        for (aspect, base) in kept.iter_mut().flat_map(|w| w.guard.iter_mut()) {
            if base.is_some() && written.contains(aspect) {
                *base = overlay::aspect_stamp(world, aspect);
            }
        }
        for taken in kept.iter_mut().filter_map(|w| w.take.as_mut()) {
            taken.settle(world, false);
        }
    }
    kept
}

/// The first aspect of a write's [`Write::guard`] the game changed since the write was made: its
/// stamp differs now, unless a write applied before changed it (`written`), or the game changed
/// it before an earlier write of it (`lost`). An aspect the world cannot stamp now counts as
/// unchanged, but a slot that is gone as changed: what it held is elsewhere. A slot whose item
/// only lost durability is unchanged ([`Write::worn`]).
fn game_changed<'a>(
    write: &'a Write,
    world: &dyn World,
    written: &rustc_hash::FxHashSet<Aspect>,
    lost: &rustc_hash::FxHashSet<Aspect>,
) -> Option<&'a Aspect> {
    write.guard.iter().find_map(|(aspect, base)| {
        let changed = lost.contains(aspect)
            || (!written.contains(aspect)
                && base.is_some()
                && match overlay::aspect_stamp(world, aspect) {
                    None => matches!(aspect, Aspect::Slot(..) | Aspect::HolderSlot(..)),
                    now if now == *base => false,
                    Some(now) => !write.worn.iter().any(|(a, w)| a == aspect && *w == now),
                });
        changed.then_some(aspect)
    })
}

/// The host function `call` is the type of a closure of: `entities::set_property` of
/// `soulshale_plugin_host::api::entities::set_property::{{closure}}`.
fn call_name(call: &'static str) -> &'static str {
    let call = call.split("::{{closure}}").next().unwrap_or(call);
    let start = call
        .rmatch_indices("::")
        .nth(1)
        .map_or(0, |(i, sep)| i + sep.len());
    &call[start..]
}

/// The id of a plugin for a log line.
fn plugin_name(plugin: abi::PluginId) -> String {
    crate::Inner::resolve_stopped(plugin)
        .map_or_else(|| format!("#{plugin}"), |(_, p)| p.id().to_owned())
}

impl Take {
    /// The aspect a queued write of the same subject changes: a take of an aspect a queued
    /// write changed already is checked by that write.
    fn aspect(&self) -> Aspect {
        match self {
            Take::Entity(uuid) => Aspect::Location(uuid.to_u128()),
            Take::Slot(holder, name) => Aspect::Slot(holder.to_u128(), name.clone()),
            Take::Slots(holder, first, _) => Aspect::HolderSlot(holder.into(), *first),
            Take::Block(_, pos) => Aspect::block(*pos),
        }
    }

    /// The slots it takes; `None` for an entity or a block.
    fn slots(&self) -> Option<impl Iterator<Item = Aspect> + use<>> {
        let (name, numbers) = match self {
            Take::Slot(..) => (Some(self.aspect()), None),
            Take::Slots(holder, first, count) => {
                let key = overlay::HolderKey::from(holder);
                let slots = *first..first.saturating_add(*count);
                (
                    None,
                    Some(slots.map(move |i| Aspect::HolderSlot(key.clone(), i))),
                )
            }
            Take::Entity(_) | Take::Block(..) => return None,
        };
        Some(name.into_iter().chain(numbers.into_iter().flatten()))
    }
}

/// What the `[write]` call `$f` of trait `$w` with arguments `($p…)` takes (an
/// `Option<Take>`): the writes that can hand out something the rest of the step consumes.
macro_rules! take {
    (EntitiesWrite remove ($entity:ident)) => {
        Some($crate::api::write_behind::Take::Entity($entity))
    };
    (InventoriesWrite set_slot ($holder:ident, $slot:ident, $stack:ident)) => {
        Some($crate::api::write_behind::Take::Slot(
            $holder,
            $slot.to_owned(),
        ))
    };
    (InventoriesWrite set_slots ($holder:ident, $first:ident, $stacks:ident)) => {
        Some($crate::api::write_behind::Take::Slots(
            *$holder,
            $first,
            u32::try_from($stacks.len()).unwrap_or(u32::MAX),
        ))
    };
    (InventoriesWrite set_slot_contents ($holder:ident, $first:ident, $contents:ident)) => {
        Some($crate::api::write_behind::Take::Slots(
            *$holder,
            $first,
            u32::try_from($contents.len()).unwrap_or(u32::MAX),
        ))
    };
    ($w:ident $f:ident $p:tt) => {
        None::<$crate::api::write_behind::Take>
    };
}

pub(crate) use take;

/// What the queue function of a `[write]` call makes: what it takes, what reads see until it
/// applies, and the write.
pub type Queued = (Option<Take>, Vec<(Aspect, Seen)>, QueuedWrite);

/// Runs a `[write]` function that adds an entity and answers its UUID, as
/// [`crate::api::write_or_queue`]. Queued, the entity is a draft until its write applies:
/// `queue` answers its UUID, and writes to it wait for the write that adds it.
pub(crate) fn draft_or_queue(
    raw: abi::Ctx,
    subject: Subject,
    f: impl FnMut(&mut dyn World) -> Result<Uuid>,
    queue: impl FnOnce(&CallArgs, &dyn World) -> Result<(Uuid, Option<Take>, QueuedWrite)>,
) -> Result<Uuid> {
    let mut answer = None;
    super::write_or_queue(
        raw,
        subject,
        f,
        |args, w| {
            let (entity, take, write) = queue(args, w)?;
            let behind = w.write_behind().ok_or_else(super::Error::wrong_owner)?;
            behind.add_draft(entity);
            Ok((entity, (take, Vec::new(), write)))
        },
        |entity| {
            answer = Some(entity);
            Ok(())
        },
    )?;
    answer.ok_or_else(super::Error::wrong_owner)
}
