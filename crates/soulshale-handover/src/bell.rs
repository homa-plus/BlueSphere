//! Each thread's doorbell, and the blocking waits of owners ([`owner_wait`]) with their
//! diagnostics.

use std::fmt::Write as _;

use crate::lend::{self, Help, Request, Served};
use crate::sync::{
    Arc, AtomicBool, AtomicU32, AtomicU64, Duration, Instant, Mutex, Ordering, Sleep, lock, now,
};
use crate::{HANG_AFTER, LOG_AFTER, REPORT_AFTER, Wait};

/// What wakes a thread from its waits: a request for a world it holds, a lender that hands a
/// world over, a caller that hands one back or goes idle.
#[derive(Debug)]
pub(crate) struct Doorbell {
    rung: AtomicBool,
    /// Whether the thread sleeps in a wait, after a check that found nothing to do.
    asleep: AtomicBool,
    /// How many lends of this thread wait for their world to come back (nested): it cannot
    /// take a world offered to it meanwhile (`lend`, liveness).
    pub(crate) lending: AtomicU32,
    /// The order of the doorbells, which decides who withdraws an offer (`lend`, liveness).
    pub(crate) rank: u64,
    /// When this thread was refused last in a cycle of waits ([`owner_wait_or_refuse`]), as a
    /// number that grows with every refusal; 0 for never.
    refused: AtomicU64,
    /// Whether calls of lock waiters wait in [`Doorbell::helps`]: the one relaxed load of a
    /// wait for them.
    pub(crate) asked: AtomicBool,
    /// How often a wait of this thread found nothing to do and slept: advanced after its check.
    pub(crate) checks: AtomicU32,
    /// The calls lock waiters hand to this thread, which holds their lock (`lend`, help).
    pub(crate) helps: Mutex<Vec<Arc<Help>>>,
    /// How many such calls this thread runs now (nested): a wait for it ends with them.
    pub(crate) helping: AtomicU32,
    /// How many threads wait for a plugin's lock this thread holds ([`Awaited`]).
    pub(crate) awaited: AtomicU32,
    /// Odd while the thread runs plugin code outside host calls (`lend`, kept worlds): advanced
    /// when that starts and ends.
    plugin_code: AtomicU64,
    sleep: Sleep,
    /// The thread's name, for the wait chains.
    thread: String,
    /// What the thread waits for while it sleeps in a wait (and the token of the lock holder
    /// it waits for), for the wait chains; from the start of a wait whose target or holder is
    /// known.
    waiting: Mutex<Option<Waiting>>,
}

/// Which wait of a cycle is refused: the lowest ([`Doorbell::refused`], [`Doorbell::rank`]).
type Turn = (u64, u64);

/// What a thread waits for, in [`Doorbell::waiting`].
#[derive(Clone, Debug)]
struct Waiting {
    wait: Wait,
    target: Option<Target>,
    /// The token of the lock holder the thread waits for.
    holder: Option<u64>,
    /// The lock holder this wait hands its call to when the holder waits for this thread
    /// ([`owner_wait_or_help`]), or the thread running the handed call ([`offer_help`]).
    helper: Option<Arc<Doorbell>>,
    /// The lock holder this wait waits for by a call that cannot run there
    /// ([`owner_wait_or_refuse`]).
    lock: Option<Arc<Doorbell>>,
}

/// Whom a waiting thread waits for, for the wait chains.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    /// The world of the thread's request: next in the chain is the thread holding it.
    World(Arc<Request>),
    /// The thread that runs its call.
    Thread(Arc<Doorbell>),
    /// The caller its world is lent to.
    Lent(Arc<Request>),
    /// The caller that took one of its open worlds.
    Taken(Arc<lend::Gate>),
}

impl Doorbell {
    fn new() -> Doorbell {
        Doorbell {
            rung: AtomicBool::new(false),
            asleep: AtomicBool::new(false),
            lending: AtomicU32::new(0),
            rank: {
                // Only distinct and in creation order; not shared state.
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
            },
            refused: AtomicU64::new(0),
            asked: AtomicBool::new(false),
            checks: AtomicU32::new(0),
            helps: Mutex::new(Vec::new()),
            helping: AtomicU32::new(0),
            awaited: AtomicU32::new(0),
            plugin_code: AtomicU64::new(0),
            sleep: Sleep::default(),
            thread: std::thread::current()
                .name()
                .unwrap_or("an unnamed thread")
                .to_owned(),
            waiting: Mutex::new(None),
        }
    }

    /// Wakes the thread from its current or next wait.
    pub(crate) fn ring(&self) {
        self.rung.store(true, Ordering::SeqCst);
        self.sleep.notify();
    }

    /// Whether the thread was rung since its wait last began to check.
    pub(crate) fn is_rung(&self) -> bool {
        self.rung.load(Ordering::SeqCst)
    }

    /// The thread's wait begins to check: what rang before, the check sees.
    fn wakes(&self) {
        self.asleep.store(false, Ordering::SeqCst);
        self.rung.store(false, Ordering::SeqCst);
    }

    /// The check found nothing to do.
    fn sleeps(&self) {
        self.checks.fetch_add(1, Ordering::SeqCst);
        self.asleep.store(true, Ordering::SeqCst);
    }

    /// The thread's check that found nothing to do, while it sleeps since and nothing rang: it
    /// goes on only when another thread does something for it. `None` when it runs or is about
    /// to look again.
    fn settled(&self) -> Option<u32> {
        // In this order: an unset `rung` was cleared by a look that `asleep` and `checks` show.
        let quiet = !self.is_rung() && self.asleep.load(Ordering::SeqCst);
        quiet.then(|| self.checks.load(Ordering::SeqCst))
    }

    /// Whether this thread's wait ends in a cycle of waits with those of `others`, any of which
    /// could: every thread of the cycle picks the same one.
    fn is_refused_of(&self, others: &[Turn]) -> bool {
        others.iter().all(|&other| self.turn() < other)
    }

    fn turn(&self) -> Turn {
        (self.refused.load(Ordering::Acquire), self.rank)
    }

    /// Whether a call uses the world the thread lent last and waits for.
    pub(crate) fn lent_is_used(&self) -> bool {
        matches!(
            &*lock(&self.waiting),
            Some(Waiting { target: Some(Target::Lent(request)), .. }) if request.in_call()
        )
    }

    /// Whether the thread sleeps in its wait for `request`, not in another one nested in it.
    pub(crate) fn waits_on(&self, request: &Arc<Request>) -> bool {
        let on_it = matches!(
            &*lock(&self.waiting),
            Some(Waiting { target: Some(Target::World(r)), .. }) if Arc::ptr_eq(r, request)
        );
        on_it && self.settled().is_some()
    }
}

#[cfg(not(loom))]
std::thread_local! {
    static BELL: Arc<Doorbell> = Arc::new(Doorbell::new());
}

#[cfg(loom)]
loom::thread_local! {
    static BELL: Arc<Doorbell> = Arc::new(Doorbell::new());
}

/// The calling thread's doorbell. A thread that is ending gets a new one nobody rings; it
/// does not wait for worlds any more.
pub(crate) fn bell() -> Arc<Doorbell> {
    BELL.try_with(Arc::clone)
        .unwrap_or_else(|_| Arc::new(Doorbell::new()))
}

/// Wakes a thread from its [`owner_wait`]: for the end of a wait that does not wake by itself
/// (a lock that is released rings the threads waiting for it).
#[derive(Clone, Debug)]
pub struct Waker(Arc<Doorbell>);

impl Waker {
    /// Wakes the thread; its wait checks its condition again.
    pub fn wake(&self) {
        self.0.ring();
    }

    /// The thread's [`ThreadToken`].
    pub fn token(&self) -> ThreadToken {
        ThreadToken(self.0.rank)
    }
}

/// The [`Waker`] of the calling thread.
pub fn waker() -> Waker {
    Waker(bell())
}

/// What a wait's check found.
pub(crate) enum Check<R> {
    /// The wait is over.
    Done(R),
    /// Not yet: sleep at most this long, or until the doorbell rings.
    Sleep(Duration),
}

/// Blocks until `ready` gives a value. Every blocking wait of a thread that may own a world
/// goes through here (lint `owner_waits`): while it waits, it lends the worlds this thread
/// holds ([`crate::Slot::hold`]) to the threads that wait for them, so no wait cycle can form.
/// `ready` is checked when the doorbell rings and at least every [`Wait`] poll interval.
pub fn owner_wait<R>(wait: Wait, ready: impl FnMut() -> Option<R>) -> R {
    owner_wait_for(wait, None, ready)
}

/// [`owner_wait`] for a wait that ends only when the thread of `holder` goes on (the holder
/// of a lock): its requests for a world this thread owns but cannot lend now are declined
/// instead of waiting for this thread forever.
pub fn owner_wait_for<R>(
    wait: Wait,
    holder: Option<ThreadToken>,
    mut ready: impl FnMut() -> Option<R>,
) -> R {
    let poll = wait.poll();
    let waiting_for = holder.map(|t| t.0);
    wait_for(wait, None, waiting_for, || {
        ready().map_or(Check::Sleep(poll), Check::Done)
    })
}

/// What a lock wait of [`owner_wait_or_help`] ended with.
#[derive(Debug)]
pub enum LockWait<R> {
    /// `ready` gave a value.
    Ready(R),
    /// The lock's holder waits for this thread, directly or through other threads' waits, and
    /// this thread cannot serve what it holds: hand the call to the holder ([`offer_help`]).
    Help,
}

/// [`owner_wait_for`] the thread of `holder`, which holds a lock this thread waits for, by a
/// call that can run on the holder instead: when the holder waits for this thread and this
/// thread cannot serve it, the wait ends with [`LockWait::Help`] instead of declining the
/// holder's requests (`lend`, help).
pub fn owner_wait_or_help<R>(
    wait: Wait,
    holder: &Waker,
    mut ready: impl FnMut() -> Option<R>,
) -> LockWait<R> {
    let poll = wait.poll();
    let watch = Watch::new(wait, None, Some(holder.0.rank), Some(Arc::clone(&holder.0)));
    match wait_loop(watch, 0, Lock::Help(&holder.0), || {
        ready().map_or(Check::Sleep(poll), Check::Done)
    }) {
        Some(result) => LockWait::Ready(result),
        None => LockWait::Help,
    }
}

/// [`owner_wait_for`] the thread of `holder`, which holds a lock this thread waits for, by a
/// call that cannot run on the holder ([`offer_help`] answered that it did not run): the
/// holder's requests this thread cannot serve are declined. `None` when the lock can never
/// come free while this thread waits: its holder waits for this thread to go on (it lent this
/// thread the world of the call, or waits for a lock this thread holds) and no thread on the
/// way can hand its call over. Of the waits like this one in such a cycle one ends, that of the
/// thread whose last refusal is the longest ago, and the others go on.
pub fn owner_wait_or_refuse<R>(
    wait: Wait,
    holder: &Waker,
    mut ready: impl FnMut() -> Option<R>,
) -> Option<R> {
    let poll = wait.poll();
    let mut watch = Watch::new(wait, None, Some(holder.0.rank), None);
    watch.lock_of(&holder.0);
    let bell = Arc::clone(&watch.bell);
    let result = wait_loop(watch, 0, Lock::Refuse(&holder.0), || {
        ready().map_or(Check::Sleep(poll), Check::Done)
    });
    if result.is_none() {
        // Only orders the refusals; not shared state.
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        bell.refused.store(now, Ordering::Release);
    }
    result
}

/// What a call handed to a lock's holder ([`offer_help`]) ended with.
#[derive(Debug)]
pub struct Helped<R> {
    /// Whether the holder ran the call (it holds the lock): this thread must not run it.
    pub ran: bool,
    /// What `ready` gave while the call was not taken yet (the lock came free).
    pub ready: Option<R>,
}

/// Hands `run` to the thread of `holder`, which runs it at its next wait, nested in the call
/// that holds the lock (as a nested event of that call), while this thread waits without
/// serving: the worlds it holds are the holder's to lend meanwhile. `run` answers whether it
/// ran (`false` when that thread no longer holds the lock); `ready` is asked as long as the
/// holder has not taken the call, which is withdrawn once `ready` gives a value.
pub fn offer_help<R>(
    holder: &Waker,
    ready: impl FnMut() -> Option<R>,
    run: &mut dyn FnMut() -> bool,
) -> Helped<R> {
    lend::offer(&holder.0, ready, run)
}

/// A thread's identity for [`owner_wait_for`]: never 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadToken(u64);

impl ThreadToken {
    /// The token as a number (never 0), to keep in an atomic.
    pub fn get(self) -> u64 {
        self.0
    }

    /// The token of a number from [`ThreadToken::get`]; `None` for 0.
    pub fn from_raw(raw: u64) -> Option<ThreadToken> {
        (raw != 0).then_some(ThreadToken(raw))
    }
}

/// The calling thread's [`ThreadToken`] (one thread-local read).
pub fn thread_token() -> ThreadToken {
    BELL.try_with(|bell| ThreadToken(bell.rank))
        .unwrap_or_else(|_| ThreadToken(bell().rank))
}

/// [`owner_wait`] with a check that says how long to sleep, and whom the thread waits for.
pub(crate) fn wait_for<R>(
    wait: Wait,
    target: Option<Target>,
    waiting_for: Option<u64>,
    check: impl FnMut() -> Check<R>,
) -> R {
    wait_watched(Watch::new(wait, target, waiting_for, None), check)
}

/// [`wait_for`] with the wait already in the wait chains (a request posted after it).
pub(crate) fn wait_watched<R>(watch: Watch, check: impl FnMut() -> Check<R>) -> R {
    match wait_loop(watch, 0, Lock::None, check) {
        Some(result) => result,
        None => unreachable!("only a wait for a lock's holder ends without a result"),
    }
}

/// What a wait does when the holder of the lock it waits for waits for this thread.
#[derive(Clone, Copy)]
enum Lock<'a> {
    /// Nothing: it waits for no such holder.
    None,
    /// It ends, to hand its call to that holder ([`owner_wait_or_help`]).
    Help(&'a Arc<Doorbell>),
    /// It ends when nothing else ends the cycle ([`owner_wait_or_refuse`]).
    Refuse(&'a Arc<Doorbell>),
}

/// How soon a wait looks again whether every thread of a cycle checked its wait ([`Cycle`]). Much
/// longer than a look takes, or the threads of a cycle hardly ever sleep at the same moment: a
/// look takes about 0.1 s in Miri.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(miri) { 200 } else { 1 });

/// How soon a wait that is [`Served::Unsure`] looks again first: twice as long each time, up to
/// [`LOOK_AGAIN`]. The other threads usually sleep again within microseconds.
const LOOK_FIRST: Duration = Duration::from_micros(if cfg!(miri) { 50_000 } else { 50 });

/// The timeout of a wait that is [`Served::Unsure`]; `next` grows.
fn look_again(timeout: Duration, next: &mut Duration) -> Duration {
    let timeout = timeout.min(*next);
    *next = (*next * 2).min(LOOK_AGAIN);
    timeout
}

/// A cycle of waits through this thread that only a refusal ends: its threads, each with its
/// [`Doorbell::checks`] when the cycle was seen first.
///
/// A thread whose wait just ended still shows in the wait chains until it runs, so a chain can
/// look like a cycle. It is one once every thread checked its wait after that and still waits:
/// each goes on only when the next one does, and this one did nothing meanwhile.
struct Cycle(Vec<(Arc<Doorbell>, u32)>);

impl Cycle {
    fn seen(threads: Vec<Arc<Doorbell>>) -> Cycle {
        let checked = |bell: Arc<Doorbell>| {
            let checks = bell.checks.load(Ordering::Acquire);
            bell.ring();
            (bell, checks)
        };
        Cycle(threads.into_iter().map(checked).collect())
    }

    /// Whether it still goes through `threads`, who all checked their waits and sleep: one that
    /// was rung may have what it waits for (a lock handed to it).
    fn is_sure(&self, threads: &[Arc<Doorbell>]) -> bool {
        self.0.len() == threads.len()
            && self.0.iter().zip(threads).all(|((bell, checks), now)| {
                Arc::ptr_eq(bell, now) && bell.settled().is_some_and(|now| now != *checks)
            })
    }

    fn is_of(&self, threads: &[Arc<Doorbell>]) -> bool {
        self.0.len() == threads.len()
            && (self.0.iter().zip(threads)).all(|((bell, _), now)| Arc::ptr_eq(bell, now))
    }
}

/// The loop of the waits: checks, runs the calls lock waiters handed to this thread, serves
/// what this thread holds and sleeps. `None` when the lock holder `by` this thread waits for
/// waits for this thread ([`Lock`]). `jobs`: the chunk
/// jobs a [`Wait::ChunkLoad`] waits for (`lend::as_job`), 0 for any.
fn wait_loop<R>(
    mut watch: Watch,
    jobs: u64,
    by: Lock<'_>,
    mut check: impl FnMut() -> Check<R>,
) -> Option<R> {
    let bell = Arc::clone(&watch.bell);
    let wait = watch.wait;
    let waiting_for = watch.holder;
    let mut cycle: Option<Cycle> = None;
    let mut again = LOOK_FIRST;
    loop {
        // A ring after `listen` ends the sleep below; whatever rang before it (a request, a
        // changed condition) the check and the serving after it see.
        let listener = bell.sleep.listen();
        bell.wakes();
        // The own condition first: a world offered to this thread is taken before it lends
        // its own (`lend`, offers).
        let mut timeout = match check() {
            Check::Done(result) => return Some(result),
            Check::Sleep(timeout) => timeout,
        };
        let served = if lend::run_helps(&bell, None) {
            Served::Answered
        } else {
            lend::serve_holds(wait, waiting_for, jobs, matches!(by, Lock::Help(_)))
        };
        match served {
            Served::Nothing => {}
            Served::Unsure => timeout = look_again(timeout, &mut again),
            Served::Answered => {
                cycle = None;
                continue;
            }
        }
        match by {
            Lock::None => {}
            Lock::Help(holder) => {
                // A call handed to this thread meanwhile runs first: it may end the cycle.
                if lend::needs_help(holder) && !bell.asked.load(Ordering::Relaxed) {
                    return None;
                }
            }
            Lock::Refuse(holder) => match way_to(holder, bell.rank) {
                Some(way) if way.last == Hop::Thread && way.helpers.is_empty() => {
                    match &cycle {
                        Some(cycle)
                            if cycle.is_sure(&way.threads)
                                && bell.is_refused_of(&way.refusable) =>
                        {
                            return None;
                        }
                        Some(cycle) if cycle.is_of(&way.threads) => {}
                        _ => cycle = Some(Cycle::seen(way.threads)),
                    }
                    timeout = timeout.min(LOOK_AGAIN);
                }
                Some(way) if way.last == Hop::Thread => {
                    cycle = None;
                    way.helpers.iter().for_each(|bell| bell.ring());
                }
                _ => cycle = None,
            },
        }
        bell.sleeps();
        watch.sleeping();
        Sleep::wait(listener, timeout.min(REPORT_AFTER));
    }
}

/// [`wait_for`] without serving what this thread holds (they are lent with a call handed to
/// a lock's holder, `lend`, help: `own`); it still runs the calls handed to this thread.
pub(crate) fn wait_quiet<R>(
    watch: Watch,
    own: &lend::Handed,
    mut check: impl FnMut() -> Check<R>,
) -> R {
    // Whether worlds of an earlier call it handed over came back.
    let mut serves = false;
    let mut again = LOOK_FIRST;
    let mut watch = watch;
    let bell = Arc::clone(&watch.bell);
    loop {
        let listener = bell.sleep.listen();
        bell.wakes();
        let mut timeout = match check() {
            Check::Done(result) => return result,
            Check::Sleep(timeout) => timeout,
        };
        if lend::run_helps(&bell, Some(own)) {
            continue;
        }
        // Also those it lent before, which are free again.
        serves |= lend::reclaim() || lend::end_lends() != Served::Nothing;
        if serves {
            match lend::serve_holds(watch.wait, None, 0, true) {
                Served::Nothing => {}
                Served::Unsure => timeout = look_again(timeout, &mut again),
                Served::Answered => continue,
            }
        }
        bell.sleeps();
        watch.sleeping();
        Sleep::wait(listener, timeout.min(REPORT_AFTER));
    }
}

/// A blocking wait of an owner that sleeps on a wake-up of its own with a short timeout (a
/// channel's receive, the event of a fork-join), where [`owner_wait`] would wake later than
/// that wake-up. Call [`PollingWait::serve`] before each sleep: it serves and declines as
/// [`owner_wait`] does, within one sleep of a request, and the wait shows in the wait chains
/// and the logs alike.
#[derive(Debug)]
pub struct PollingWait(Watch, u64);

impl PollingWait {
    /// A wait of this kind starts.
    pub fn new(wait: Wait) -> PollingWait {
        PollingWait(Watch::new(wait, None, None, None), 0)
    }

    /// A [`Wait::ChunkLoad`] for the chunk jobs run with `jobs` ([`as_job`](crate::as_job)):
    /// it declines only the generator threads that run one of them, the others wait.
    pub fn for_jobs(wait: Wait, jobs: u64) -> PollingWait {
        PollingWait(Watch::new(wait, None, None, None), jobs)
    }

    /// Before a sleep of the wait.
    pub fn serve(&mut self) {
        self.answer();
        self.0.sleeping();
    }

    /// [`PollingWait::serve`] without a sleep after it: before work the waiting thread does
    /// itself, which may go on without a sleep for as long as it finds some.
    pub fn answer(&mut self) {
        let bell = Arc::clone(&self.0.bell);
        lend::run_helps(&bell, None);
        lend::serve_holds(self.0.wait, None, self.1, false);
    }
}

/// The diagnostics of one blocking wait: what the thread waits for while it sleeps (for the
/// wait chains), the chain after [`REPORT_AFTER`] (a warning if it is a cycle, else at debug
/// level) and a warning with it after [`HANG_AFTER`], and a debug log of a wait over
/// [`LOG_AFTER`] when it ends.
#[derive(Debug)]
pub(crate) struct Watch {
    bell: Arc<Doorbell>,
    wait: Wait,
    target: Option<Target>,
    holder: Option<u64>,
    helper: Option<Arc<Doorbell>>,
    lock: Option<Arc<Doorbell>>,
    /// Counts the wait at the lock's holder.
    awaited: Option<Awaited>,
    since: Option<Instant>,
    /// How far the wait has been reported: 0 not yet, 1 at debug level, 2 as a warning.
    reported: u8,
    /// What the thread waited for before this wait (an outer wait this one is nested in, as a
    /// lend in a wait for a world): it shows in the wait chains again when this one ends.
    outer: Option<Waiting>,
}

/// Counts a wait for a plugin's lock at the lock's holder, whose calls on other worlds then go
/// before those of threads nobody waits for (`lend`, turns).
#[derive(Debug)]
struct Awaited(Arc<Doorbell>);

impl Awaited {
    fn new(holder: &Arc<Doorbell>) -> Awaited {
        holder.awaited.fetch_add(1, Ordering::Relaxed);
        Awaited(Arc::clone(holder))
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        self.0.awaited.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Watch {
    /// A wait for `target` or the lock holder `holder` shows in the wait chains from its
    /// start: a request it declines because it would close a cycle ([`waited_for`]) must see
    /// it before this thread first sleeps.
    pub(crate) fn new(
        wait: Wait,
        target: Option<Target>,
        holder: Option<u64>,
        helper: Option<Arc<Doorbell>>,
    ) -> Watch {
        let bell = bell();
        let outer = lock(&bell.waiting).clone();
        if target.is_some() || holder.is_some() {
            *lock(&bell.waiting) = Some(Waiting {
                wait,
                target: target.clone(),
                holder,
                helper: helper.clone(),
                lock: None,
            });
        }
        Watch {
            bell,
            wait,
            target,
            holder,
            awaited: helper.as_ref().map(Awaited::new),
            helper,
            lock: None,
            since: None,
            reported: 0,
            outer,
        }
    }

    /// The wait is for the lock the thread of `holder` holds, by a call that cannot run there.
    fn lock_of(&mut self, holder: &Arc<Doorbell>) {
        self.lock = Some(Arc::clone(holder));
        self.awaited = Some(Awaited::new(holder));
        if let Some(waiting) = lock(&self.bell.waiting).as_mut() {
            waiting.lock = Some(Arc::clone(holder));
        }
    }

    /// The thread is about to sleep.
    fn sleeping(&mut self) {
        let at = now();
        let since = *self.since.get_or_insert_with(|| {
            *lock(&self.bell.waiting) = Some(Waiting {
                wait: self.wait,
                target: self.target.clone(),
                holder: self.holder,
                helper: self.helper.clone(),
                lock: self.lock.clone(),
            });
            at
        });
        if self.reported < 2 && self.wait.reported() {
            self.report(at.duration_since(since));
        }
    }

    /// Reports a long wait. Most waits over [`REPORT_AFTER`] are a slow tick (an overloaded
    /// machine, a long chunk generation, a plugin's long task) that the tick time and "Can't
    /// keep up!" show already, as on Paper: they go to the debug log. A cycle of waits or a wait
    /// over [`HANG_AFTER`] is a hang: a warning with the chain.
    fn report(&mut self, waited: Duration) {
        if waited >= HANG_AFTER {
            self.reported = 2;
            let (chain, _) = chain(&self.bell);
            log::warn!(
                "A thread waits longer than {} s: {chain}",
                HANG_AFTER.as_secs()
            );
        } else if self.reported == 0 && waited >= REPORT_AFTER {
            let (chain, cycle) = chain(&self.bell);
            if cycle {
                self.reported = 2;
                log::warn!("A thread waits longer than 1 s: {chain}");
            } else {
                self.reported = 1;
                log::debug!("A thread waits longer than 1 s: {chain}");
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let Some(since) = self.since else {
            if self.target.is_some() || self.holder.is_some() {
                *lock(&self.bell.waiting) = self.outer.take();
            }
            return;
        };
        *lock(&self.bell.waiting) = self.outer.take();
        let waited = now().duration_since(since);
        if waited >= LOG_AFTER {
            log::debug!(
                "'{}' waited {} µs for {}{}",
                self.bell.thread,
                waited.as_micros(),
                self.wait.what(),
                self.target.as_ref().map_or(String::new(), Target::named)
            );
        }
    }
}

impl Target {
    /// The world's name, or the thread's, as it follows the kind of wait.
    fn named(&self) -> String {
        match self {
            Target::World(request) => format!(" {}", request.core.name),
            Target::Thread(bell) => format!(" from '{}'", bell.thread),
            Target::Lent(request) => format!(" from '{}'", request.caller.thread),
            Target::Taken(gate) => gate
                .taker()
                .map_or(String::new(), |r| format!(" from '{}'", r.caller.thread)),
        }
    }
}

/// The chain of waits from `start`: whom it waits for, whom that one waits for, … until a
/// thread that runs, a wait for no known thread, or a cycle (then with `true`).
fn chain(start: &Arc<Doorbell>) -> (String, bool) {
    let mut out = String::new();
    let mut seen: Vec<*const Doorbell> = Vec::new();
    let mut at = Arc::clone(start);
    loop {
        if seen.contains(&std::ptr::from_ref(&*at)) {
            out.push_str(" (a cycle)");
            return (out, true);
        }
        seen.push(std::ptr::from_ref(&*at));
        let waiting = lock(&at.waiting).clone();
        let Some(Waiting { wait, target, .. }) = waiting else {
            let _ = write!(out, "'{}' runs", at.thread);
            break;
        };
        let _ = write!(out, "'{}' waits for {}", at.thread, wait.what());
        let Some(target) = target else {
            break;
        };
        out.push_str(&target.named());
        at = match target {
            Target::Thread(bell) => bell,
            Target::Lent(request) => Arc::clone(&request.caller),
            Target::Taken(gate) => match gate.taker() {
                Some(request) => Arc::clone(&request.caller),
                None => break,
            },
            Target::World(request) => {
                let Some(holder) = request.core.holder() else {
                    out.push_str(" (its owner has not reached a safe point yet)");
                    break;
                };
                holder
            }
        };
        out.push_str(" → ");
    }
    (out, false)
}

/// The threads the thread of `start` waits for, directly or through their own waits, as far
/// as the wait chain reaches (the holder of a lock one of them waits for ends it): a request
/// of one of these threads for a world `start` cannot lend now waits for `start`'s own wait,
/// so it would close a cycle. Unless the chain passes a lock wait that hands its call to the
/// lock's holder, or a thread that runs such a call, before it reaches that thread: the help
/// ends that cycle (`lend`, help). A world lent to a caller that is between its calls ends the
/// chain: the lender takes it back without that caller. So does one offered to a caller that did
/// not take it yet: the caller takes it or the lender withdraws it.
///
/// A thread whose wait just ended, or that is about to serve the one before it, still shows in
/// the wait chains until it runs. So only settled threads are on the chain
/// ([`Doorbell::settled`]), and it is read until two reads agree: then all of them slept at the
/// moment between the two, and none goes on unless another one does.
pub(crate) fn waited_for(start: &Arc<Doorbell>) -> Chain {
    let mut chain = walk(start);
    loop {
        let again = walk(start);
        if again.settled == chain.settled && again.ranks == chain.ranks {
            return again;
        }
        chain = again;
    }
}

/// One read of [`waited_for`].
fn walk(start: &Arc<Doorbell>) -> Chain {
    let mut chain = Chain::default();
    let mut at = Arc::clone(start);
    let mut helped = start.helping.load(Ordering::Relaxed) > 0;
    loop {
        let Some(Waiting {
            target,
            holder,
            helper,
            lock: by,
            ..
        }) = lock(&at.waiting).clone()
        else {
            break;
        };
        if helper.is_some() && !Arc::ptr_eq(&at, start) {
            chain.helped.push(Arc::clone(&at));
        }
        helped |= helper.is_some();
        if let Some(holder) = holder
            && !chain.contains(holder)
        {
            chain.ranks.push((holder, helped));
        }
        let next = match target {
            Some(Target::Thread(bell)) => bell,
            Some(Target::Lent(request)) if request.between_calls() => break,
            // It is taken or withdrawn soon.
            Some(Target::Lent(request)) if request.is_offer() => {
                chain.unsure = true;
                break;
            }
            Some(Target::Lent(request)) => Arc::clone(&request.caller),
            Some(Target::Taken(gate)) => match gate.taker() {
                Some(request) => Arc::clone(&request.caller),
                None => break,
            },
            Some(Target::World(request)) => match request.core.holder() {
                Some(holder) => {
                    if request.whole {
                        chain.wholes.push(Arc::clone(&holder));
                    }
                    holder
                }
                None => break,
            },
            None => match by {
                Some(holder) => holder,
                None => break,
            },
        };
        if next.rank == start.rank || chain.settled.iter().any(|&(r, _)| r == next.rank) {
            break;
        }
        let Some(check) = next.settled() else {
            // One that runs outside of waits looks itself when it waits again.
            chain.unsure = lock(&next.waiting).is_some();
            break;
        };
        helped |= next.helping.load(Ordering::Relaxed) > 0;
        chain.settled.push((next.rank, check));
        if !chain.contains(next.rank) {
            chain.ranks.push((next.rank, helped));
        }
        at = next;
    }
    chain
}

/// The wait chain of a thread ([`waited_for`]).
#[derive(Default)]
pub(crate) struct Chain {
    /// The threads it waits for: their tokens, and whether a help ends the cycle through them.
    ranks: Vec<(u64, bool)>,
    /// Those of them that wait themselves, with the check they sleep since.
    settled: Vec<(u64, u32)>,
    /// Whether it ends at a waiting thread that is about to look again.
    pub(crate) unsure: bool,
    /// The threads on it that hold a view of a world another one on it needs whole: they
    /// decline that request.
    pub(crate) wholes: Vec<Arc<Doorbell>>,
    /// The lock waits on the chain that hand their call to their lock's holder: they look
    /// again whether the holder waits for them when a request waits for them through it.
    pub(crate) helped: Vec<Arc<Doorbell>>,
}

impl Chain {
    fn contains(&self, rank: u64) -> bool {
        self.ranks.iter().any(|&(r, _)| r == rank)
    }

    /// Whether the thread `rank` is on the chain: `Some(true)` when a help ends the cycle
    /// through it.
    pub(crate) fn find(&self, rank: u64) -> Option<bool> {
        self.ranks
            .iter()
            .find(|&&(r, _)| r == rank)
            .map(|&(_, helped)| helped)
    }
}

/// This thread starts or ends plugin code outside host calls ([`Doorbell::plugin_code`]).
pub(crate) fn turn_plugin_code() {
    let _ = BELL.try_with(|bell| {
        // Only this thread writes it.
        let turns = bell.plugin_code.load(Ordering::Relaxed);
        bell.plugin_code.store(turns + 1, Ordering::Release);
    });
}

/// The thread at the end of the wait chain from `start` and its [`Doorbell::plugin_code`], when
/// it runs plugin code outside host calls now.
pub(crate) fn plugin_code_behind(start: &Arc<Doorbell>) -> Option<(u64, u64)> {
    let mut at = Arc::clone(start);
    // Longer chains, and cycles, end in their own way.
    for _ in 0..16 {
        let Some(waiting) = lock(&at.waiting).clone() else {
            let code = at.plugin_code.load(Ordering::Acquire);
            return (code % 2 == 1).then_some((at.rank, code));
        };
        at = match waiting.target {
            Some(Target::Thread(bell)) => bell,
            Some(Target::Lent(request)) => Arc::clone(&request.caller),
            Some(Target::Taken(gate)) => Arc::clone(&gate.taker()?.caller),
            Some(Target::World(request)) => request.core.holder_or_owner()?,
            None => waiting.helper.or(waiting.lock)?,
        };
    }
    None
}

/// The last wait on the way to a thread ([`way_to`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hop {
    /// For a world the thread holds or owns, which its waits lend or decline.
    World,
    /// For the thread to go on: it uses a world lent to it, runs a call handed to it or holds a
    /// lock.
    Thread,
}

/// How a thread waits for another one ([`way_to`]).
pub(crate) struct Way {
    pub(crate) last: Hop,
    /// The lock waits on the way that hand their call to their lock's holder.
    helpers: Vec<Arc<Doorbell>>,
    /// The waits on the way that can end without their lock ([`owner_wait_or_refuse`]) and are
    /// waited for as such a wait must be to end: until their thread goes on.
    refusable: Vec<Turn>,
    /// The threads on the way, from the first one on.
    threads: Vec<Arc<Doorbell>>,
}

/// How the thread of `from` waits for the thread `rank`, directly or through the waits of
/// others (a world's holder or, without one, its owner; a lock's holder); `None` when it does
/// not.
pub(crate) fn way_to(from: &Arc<Doorbell>, rank: u64) -> Option<Way> {
    let mut threads: Vec<Arc<Doorbell>> = Vec::new();
    let mut helpers = Vec::new();
    let mut refusable = Vec::new();
    let mut last = Hop::Thread;
    let mut at = Arc::clone(from);
    loop {
        if at.rank == rank {
            return Some(Way {
                last,
                helpers,
                refusable,
                threads,
            });
        }
        if threads.iter().any(|t| t.rank == at.rank) {
            return None;
        }
        threads.push(Arc::clone(&at));
        // Before the wait: a refused thread's turn changes once its wait is off the chains.
        let turn = at.turn();
        let waiting = lock(&at.waiting).clone()?;
        (at, last) = match waiting.target {
            Some(Target::Thread(bell)) => (bell, Hop::Thread),
            // Between its calls the lender takes the world back without the caller.
            Some(Target::Lent(request)) if request.between_calls() => {
                (Arc::clone(&request.caller), Hop::World)
            }
            Some(Target::Lent(request)) => (Arc::clone(&request.caller), Hop::Thread),
            Some(Target::Taken(gate)) => (Arc::clone(&gate.taker()?.caller), Hop::Thread),
            Some(Target::World(request)) => (request.core.holder_or_owner()?, Hop::World),
            None => {
                if waiting.helper.is_some() {
                    helpers.push(Arc::clone(&at));
                } else if waiting.lock.is_some() && last == Hop::Thread {
                    refusable.push(turn);
                }
                (waiting.helper.or(waiting.lock)?, Hop::Thread)
            }
        };
    }
}
