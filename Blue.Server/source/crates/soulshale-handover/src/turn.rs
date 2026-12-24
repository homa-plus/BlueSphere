//! Turns: how long a world's owner lends the world before it goes on itself, however many
//! threads ask again at once (threads of a plugin that read blocks without a pause).
//!
//! - Every serve ends after [`TURN`]; requests left wait for the next one. A lease between calls
//!   is over after as long. A call is never cut short, and an offer nobody took yet is never
//!   withdrawn on time alone (`lend`, liveness).
//! - Inside a tick ([`Point::Tick`]) the callers a world served rest afterwards, a multiple of
//!   the time it was lent ([`Window`]), so the tick keeps most of its time. A caller not served
//!   in the window yet gets its call at the next safe point: a rest never makes a single call
//!   wait. Between ticks ([`Point::Between`]) and in the owner's waits ([`Point::Wait`]) nobody
//!   rests: the owner looks at its own work after each turn.

use super::{Arc, Core, Doorbell, Duration, Frame, Ordering, Request, lock, now};

/// How long one serve lends the world at most, and a lease lasts at most.
pub(super) const TURN: Duration = Duration::from_millis(1);

/// How often the time a world was lent inside a tick its callers rest: a tenth of the tick is
/// theirs at most.
const REST: u64 = 9;

/// [`REST`] of the callers others wait for ([`Request::is_awaited`]): half of the tick.
const REST_AWAITED: u64 = 1;

/// [`Core::look_at`]: no request waits that the steps of a tick can serve.
const NEVER: u64 = u64::MAX;

/// Where an owner serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Point {
    /// A safe point inside a tick.
    Tick,
    /// Between ticks.
    Between,
    /// A blocking wait of the owner.
    Wait,
}

/// The callers a world served inside the tick, which rest until its time ([`Core::clock`]).
#[derive(Debug, Default)]
struct Window {
    until: u64,
    served: Vec<u64>,
}

impl Window {
    /// When the caller `rank` may have the world: 0 for at once.
    fn ready_at(&self, rank: u64, now: u64) -> u64 {
        if self.until > now && self.served.contains(&rank) {
            self.until
        } else {
            0
        }
    }

    /// The caller `rank` had the world from `from` to `to`.
    fn served(&mut self, rank: u64, [from, to]: [u64; 2], rest: u64) {
        if self.until <= from {
            self.served.clear();
        }
        if !self.served.contains(&rank) {
            self.served.push(rank);
        }
        let rest = to.saturating_sub(from).saturating_mul(rest);
        self.until = self.until.max(to).saturating_add(rest);
    }
}

/// The rests of a world's callers in its tick.
#[derive(Debug, Default)]
pub(super) struct Rests {
    plain: Window,
    awaited: Window,
}

impl Rests {
    fn ready_at(&self, request: &Request, now: u64) -> u64 {
        let window = if request.is_awaited() {
            &self.awaited
        } else {
            &self.plain
        };
        window.ready_at(request.caller.rank, now)
    }
}

impl Request {
    /// Whether others wait for its caller: a thread that has worlds, the server's thread, a
    /// chunk job, or the holder of a plugin's lock another thread waits for.
    fn is_awaited(&self) -> bool {
        self.owner
            || self.generator
            || self.job != 0
            || self.caller.awaited.load(Ordering::Relaxed) > 0
    }
}

impl Core {
    /// Nanoseconds since the slot was made.
    pub(super) fn clock(&self) -> u64 {
        u64::try_from(now().duration_since(self.born).as_nanos()).unwrap_or(NEVER)
    }

    /// Notes for the steps of a tick when they can serve `request`, which was just queued.
    pub(super) fn expect(&self, rests: &Rests, request: &Request) {
        let at = rests.ready_at(request, self.clock());
        self.look_at.fetch_min(at, Ordering::Release);
    }

    /// Whether a step of a tick may find a request it can serve now (without a lock).
    pub(super) fn is_due(&self) -> bool {
        match self.look_at.load(Ordering::Acquire) {
            0 => true,
            NEVER => false,
            at => at <= self.clock(),
        }
    }

    /// Whether requests wait that a later step of the tick can serve.
    pub(super) fn rests(&self) -> bool {
        self.pending.load(Ordering::Relaxed) && self.look_at.load(Ordering::Acquire) != NEVER
    }

    /// Takes the request `frame` serves next off the queue: the oldest, inside a tick first
    /// those others wait for, then those only a whole world can serve. Never one of the thread
    /// `me` itself: a call handed to it waits inside that request's wait (`lend`, help).
    fn next_turn(&self, frame: &Frame, me: &Arc<Doorbell>, point: Point) -> Option<Arc<Request>> {
        let mut state = lock(&self.state);
        let now = self.clock();
        let (_, at) = state
            .queue
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                frame.serves(r)
                    && !r.covered.load(Ordering::Acquire)
                    && !Arc::ptr_eq(&r.caller, me)
                    && (point != Point::Tick || state.rests.ready_at(r, now) <= now)
            })
            .map(|(at, r)| {
                let class = match point {
                    Point::Tick if r.is_awaited() => 0,
                    Point::Tick if !(frame.whole && r.whole) => 2,
                    _ => 1,
                };
                (class, at)
            })
            .min()?;
        let request = state.queue.remove(at);
        if state.queue.is_empty() {
            self.pending.store(false, Ordering::Relaxed);
        }
        request
    }

    /// Lends the world of `frame` for one turn; whether it lent it.
    pub(super) fn turn(&self, frame: &Frame, me: &Arc<Doorbell>, point: Point) -> bool {
        if point == Point::Between {
            lock(&self.state).rests = Rests::default();
            self.look_at.store(0, Ordering::Release);
        }
        let started = now();
        let mut served = false;
        while let Some(request) = self.next_turn(frame, me, point) {
            let from = self.clock();
            super::lend_to(frame, &request);
            served = true;
            if point == Point::Tick {
                let awaited = request.is_awaited();
                let mut state = lock(&self.state);
                let (window, rest) = if awaited {
                    (&mut state.rests.awaited, REST_AWAITED)
                } else {
                    (&mut state.rests.plain, REST)
                };
                window.served(request.caller.rank, [from, self.clock()], rest);
            }
            if now().duration_since(started) >= TURN {
                break;
            }
        }
        if point == Point::Tick {
            let state = lock(&self.state);
            let now = self.clock();
            let next = (state.queue.iter())
                .filter(|r| frame.serves(r))
                .map(|r| state.rests.ready_at(r, now))
                .min();
            self.look_at.store(next.unwrap_or(NEVER), Ordering::Release);
        }
        served
    }
}

#[cfg(all(test, not(loom)))]
#[path = "turn_tests.rs"]
mod tests;
