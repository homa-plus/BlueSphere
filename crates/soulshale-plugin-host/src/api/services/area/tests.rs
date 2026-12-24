//! `may_area` against `may` for each block, with providers of both kinds.

#![allow(clippy::unwrap_used, reason = "a test: a failed step fails it")]

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use soulshale_abi::services::{
    ProtectionAreaAnswer, ProtectionAreaQuery, ProtectionAreaSpec, ProtectionQuery, ProtectionSpec,
    protection_action::{BREAK, EDIT, INTERACT, PLACE},
    protection_answer::{ABSTAIN, ALLOW, DENY, MIXED},
    service_priority,
};
use soulshale_abi::{BlockBox, BlockPos, Status, Uuid, WorldHandle, size_of, status};

use crate::api::HostCall;
use crate::api::route::tests::plugin_named;
use crate::api::services::ServicesHost as _;
use crate::{Plugin, PluginHost};

const WORLD: WorldHandle = WorldHandle {
    index: 1,
    generation: 1,
};

fn area(min: [i32; 3], max: [i32; 3]) -> BlockBox {
    let pos = |[x, y, z]: [i32; 3]| BlockPos { x, y, z };
    BlockBox {
        min: pos(min),
        max: pos(max),
    }
}

/// How a provider fails.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// The call fails.
    Status,
    /// An answer that is none.
    Unknown,
    /// Allows and denies every block at once.
    Both,
}

/// A provider's regions: each answers one action in a box, a later one over the earlier.
struct Rules {
    regions: Vec<(u32, BlockBox, u32)>,
    fault: Fault,
    asked: AtomicUsize,
    /// How often its data was freed.
    freed: AtomicUsize,
}

impl Rules {
    fn new(regions: Vec<(u32, BlockBox, u32)>) -> &'static Rules {
        Rules::failing(regions, Fault::None)
    }

    fn failing(regions: Vec<(u32, BlockBox, u32)>, fault: Fault) -> &'static Rules {
        Box::leak(Box::new(Rules {
            regions,
            fault,
            asked: AtomicUsize::new(0),
            freed: AtomicUsize::new(0),
        }))
    }

    fn asked(&self) -> usize {
        self.asked.swap(0, Ordering::Relaxed)
    }
}

fn contains(area: &BlockBox, p: BlockPos) -> bool {
    (area.min.x..=area.max.x).contains(&p.x)
        && (area.min.y..=area.max.y).contains(&p.y)
        && (area.min.z..=area.max.z).contains(&p.z)
}

/// Sets or clears `len` bits from `from` on.
fn fill(bits: &mut [u64], mut from: usize, mut len: usize, on: bool) {
    while len > 0 {
        let (word, bit) = (from / 64, from % 64);
        let n = len.min(64 - bit);
        let mask = (u64::MAX >> (64 - n)) << bit;
        if on {
            bits[word] |= mask;
        } else {
            bits[word] &= !mask;
        }
        from += n;
        len -= n;
    }
}

unsafe extern "C" fn check(
    user: *mut c_void,
    query: *const ProtectionQuery,
    out: *mut u32,
) -> Status {
    // SAFETY: the test's rules; the host's arguments are valid for the call.
    let (rules, query, out) = unsafe { (&*user.cast::<Rules>(), &*query, &mut *out) };
    rules.asked.fetch_add(1, Ordering::Relaxed);
    assert!(query.action == PLACE || query.action == BREAK);
    if rules.fault == Fault::Status {
        return status::ERROR;
    }
    if rules.fault != Fault::None {
        *out = 9;
        return status::OK;
    }
    let found = |(action, area, _): &&(u32, BlockBox, u32)| {
        *action == query.action && contains(area, query.pos)
    };
    if let Some((_, _, answer)) = rules.regions.iter().rfind(found) {
        *out = *answer;
    }
    status::OK
}

unsafe extern "C" fn check_area(
    user: *mut c_void,
    query: *const ProtectionAreaQuery,
    answer: *mut ProtectionAreaAnswer,
) -> Status {
    // SAFETY: the test's rules; the host's arguments are valid for the call.
    let (rules, query, out) = unsafe { (&*user.cast::<Rules>(), &*query, &mut *answer) };
    // SAFETY: the host's masks are valid for the call.
    let (allow, deny) = unsafe { (out.allow.as_mut_slice(), out.deny.as_mut_slice()) };
    rules.asked.fetch_add(1, Ordering::Relaxed);
    assert!(query.action == PLACE || query.action == BREAK, "never EDIT");
    assert_eq!(out.answer, ABSTAIN);
    assert!(allow.iter().chain(&*deny).all(|&word| word == 0));
    match rules.fault {
        Fault::None => {}
        Fault::Status => return status::ERROR,
        Fault::Unknown => {
            out.answer = 9;
            return status::OK;
        }
        Fault::Both => {
            allow.fill(u64::MAX);
            deny.fill(u64::MAX);
            out.answer = MIXED;
            return status::OK;
        }
    }
    let BlockBox { min, max } = query.area;
    let size = |min: i32, max: i32| usize::try_from(max - min + 1).unwrap();
    let (size_x, size_z) = (size(min.x, max.x), size(min.z, max.z));
    for (action, region, answer) in &rules.regions {
        let from = [
            region.min.x.max(min.x),
            region.min.y.max(min.y),
            region.min.z.max(min.z),
        ];
        let to = [
            region.max.x.min(max.x),
            region.max.y.min(max.y),
            region.max.z.min(max.z),
        ];
        if *action != query.action || (0..3).any(|i| from[i] > to[i]) {
            continue;
        }
        if from == [min.x, min.y, min.z] && to == [max.x, max.y, max.z] {
            out.answer = *answer;
        } else if out.answer != *answer {
            out.answer = MIXED;
        }
        if allow.is_empty() {
            continue;
        }
        for y in from[1]..=to[1] {
            for z in from[2]..=to[2] {
                let row = (size(min.y, y) - 1) * size_z + size(min.z, z) - 1;
                let at = row * size_x + size(min.x, from[0]) - 1;
                let len = size(from[0], to[0]);
                fill(allow, at, len, *answer == ALLOW);
                fill(deny, at, len, *answer == DENY);
            }
        }
    }
    status::OK
}

unsafe extern "C" fn free(user: *mut c_void) {
    // SAFETY: the test's rules, which stay.
    let rules = unsafe { &*user.cast::<Rules>() };
    rules.freed.fetch_add(1, Ordering::Relaxed);
}

/// A host whose providers are asked in the order they are added.
struct Providers {
    host: PluginHost,
    plugins: Vec<Arc<Plugin>>,
}

impl Providers {
    /// One plugin per rules; `true`: with area answers.
    fn new(rules: &[(&'static Rules, bool)]) -> Providers {
        let host = PluginHost::empty();
        let mut plugins: Vec<_> = ["asker", "one", "two", "three", "four"]
            .iter()
            .take(rules.len() + 1)
            .map(|id| plugin_named(&host, id, None))
            .collect();
        plugins.rotate_left(1);
        let providers = Providers { host, plugins };
        // Of equal priorities the later registration is asked first.
        for (index, &(rules, areas)) in rules.iter().enumerate().rev() {
            providers.register(index, rules);
            if areas {
                providers.register_area(index, rules).unwrap();
            }
        }
        providers
    }

    fn call(&self, index: usize) -> HostCall<'_> {
        HostCall {
            inner: &self.host.inner,
            plugin: &self.plugins[index],
        }
    }

    fn asker(&self) -> HostCall<'_> {
        self.call(self.plugins.len() - 1)
    }

    fn register(&self, index: usize, rules: &'static Rules) {
        let spec = ProtectionSpec {
            size: size_of::<ProtectionSpec>(),
            priority: service_priority::NORMAL,
            user: std::ptr::from_ref(rules).cast_mut().cast(),
            drop: None,
            check,
        };
        self.call(index).protection_register(&spec).unwrap();
    }

    fn register_area(&self, index: usize, rules: &'static Rules) -> crate::api::Result<()> {
        let spec = ProtectionAreaSpec {
            size: size_of::<ProtectionAreaSpec>(),
            user: std::ptr::from_ref(rules).cast_mut().cast(),
            drop: Some(free),
            check: check_area,
        };
        self.call(index).protection_area_register(&spec)
    }

    fn may(&self, action: u32, pos: BlockPos) -> bool {
        self.asker()
            .may(&ProtectionQuery {
                size: size_of::<ProtectionQuery>(),
                action,
                player: Uuid::from_u128(7),
                world: WORLD,
                pos,
                target: Uuid::from_u128(0),
            })
            .unwrap()
    }

    fn may_area(&self, action: u32, area: BlockBox, denied: &mut [u64]) -> Result<u32, Status> {
        let query = ProtectionAreaQuery {
            size: size_of::<ProtectionAreaQuery>(),
            action,
            player: Uuid::from_u128(7),
            world: WORLD,
            area,
        };
        self.asker().may_area(&query, denied).map_err(|e| e.code)
    }
}

/// The blocks of a box in the order of block arrays.
fn blocks(area: BlockBox) -> impl Iterator<Item = BlockPos> {
    (area.min.y..=area.max.y).flat_map(move |y| {
        (area.min.z..=area.max.z)
            .flat_map(move |z| (area.min.x..=area.max.x).map(move |x| BlockPos { x, y, z }))
    })
}

fn volume(area: BlockBox) -> usize {
    usize::try_from(super::volume(&area).unwrap()).unwrap()
}

/// Asks `may` for every block: the mask of the denied ones and the answer for the box.
fn one_by_one(providers: &Providers, action: u32, area: BlockBox) -> (Vec<u64>, u32) {
    let volume = volume(area);
    let mut denied = vec![0u64; volume.div_ceil(64)];
    let mut count = 0;
    for (i, pos) in blocks(area).enumerate() {
        let allowed = match action {
            EDIT => providers.may(BREAK, pos) && providers.may(PLACE, pos),
            action => providers.may(action, pos),
        };
        if !allowed {
            denied[i / 64] |= 1 << (i % 64);
            count += 1;
        }
    }
    let whole = match count {
        0 => ALLOW,
        n if n == volume => DENY,
        _ => MIXED,
    };
    (denied, whole)
}

/// Small numbers that look random.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from(self.0 >> 33).unwrap() % sides
    }

    fn side(&mut self, size: u32) -> (i32, i32) {
        let int = |v: u32| i32::try_from(v).unwrap();
        let (a, b) = (int(self.roll(size + 4)) - 2, int(self.roll(size + 4)) - 2);
        (a.min(b), a.max(b))
    }

    fn rules(&mut self) -> &'static Rules {
        let regions = (0..self.roll(4)).map(|_| {
            let action = [PLACE, BREAK][self.roll(2) as usize];
            let ((x0, x1), (y0, y1), (z0, z1)) = (self.side(9), self.side(5), self.side(7));
            let answer = [ABSTAIN, ALLOW, DENY, DENY][self.roll(4) as usize];
            (action, area([x0, y0, z0], [x1, y1, z1]), answer)
        });
        Rules::new(regions.collect())
    }
}

/// Every chain of up to three providers, with and without area answers, says for a box what
/// `may` says for each of its blocks.
#[test]
fn an_area_is_answered_like_its_blocks() {
    // Miri takes 30 ms per block: 32 rounds, which have every length of the chain with every
    // choice of area answers, with one box each, the largest a little over a word of the mask.
    const ROUNDS: usize = if cfg!(miri) { 32 } else { 400 };
    let mut dice = Dice(1);
    let boxes = if cfg!(miri) {
        [([0, 0, 0], [10, 0, 5]), ([-1, 0, 1], [1, 0, 1])]
    } else {
        [([0, 0, 0], [8, 4, 6]), ([-3, 0, 1], [60, 0, 1])]
    };
    let boxes = [boxes[0], boxes[1], ([2, 1, 3], [2, 1, 3])].map(|(min, max)| area(min, max));
    for round in 0..ROUNDS {
        let kinds: Vec<_> = (0..round % 4)
            .map(|i| (dice.rules(), round >> (2 + i) & 1 != 0))
            .collect();
        let areas = kinds.iter().any(|&(_, areas)| areas);
        let providers = Providers::new(&kinds);
        let boxes = if cfg!(miri) {
            &boxes[round % 3..][..1]
        } else {
            &boxes[..]
        };
        for (area, action) in boxes
            .iter()
            .flat_map(|&area| [PLACE, BREAK, EDIT].map(|action| (area, action)))
        {
            let (expected, whole) = one_by_one(&providers, action, area);
            let mut denied = vec![u64::MAX; expected.len()];
            let answer = providers.may_area(action, area, &mut denied);
            assert_eq!(answer, Ok(whole), "{round} {action} {area:?}");
            assert_eq!(denied, expected, "{round} {action} {area:?}");
            // Without a mask an area provider may leave it open.
            let answer = providers.may_area(action, area, &mut []);
            assert!(
                answer == Ok(whole) || areas && answer == Ok(MIXED),
                "{round} {action} {area:?}: {answer:?}, not {whole}"
            );
        }
    }
}

/// `EDIT` asks the whole chain once per action: one provider allows breaking and leaves placing
/// to the next, which denies breaking. Both actions are allowed, so the edit is.
#[test]
fn an_edit_runs_the_chain_once_per_action() {
    let place = area([0, 0, 0], [15, 15, 15]);
    let first = vec![(BREAK, place, ALLOW)];
    let second = vec![(BREAK, place, DENY), (PLACE, place, ALLOW)];
    for areas in [(true, true), (true, false), (false, true), (false, false)] {
        let providers = Providers::new(&[
            (Rules::new(first.clone()), areas.0),
            (Rules::new(second.clone()), areas.1),
        ]);
        let mut denied = [0; 64];
        for action in [BREAK, PLACE, EDIT] {
            assert_eq!(providers.may_area(action, place, &mut []), Ok(ALLOW));
            assert_eq!(providers.may_area(action, place, &mut denied), Ok(ALLOW));
            assert_eq!(denied, [0; 64]);
        }
    }
}

/// A failed call, an unknown answer and a block both allowed and denied deny what no provider
/// before decided.
#[test]
fn a_bad_answer_denies() {
    let place = area([0, 0, 0], [15, 0, 7]);
    let left = area([0, 0, 0], [7, 0, 7]);
    for fault in [Fault::Status, Fault::Unknown, Fault::Both] {
        for areas in [true, false] {
            let bad = (Rules::failing(Vec::new(), fault), areas);
            let allowing = (Rules::new(vec![(PLACE, place, ALLOW)]), true);
            let half = (Rules::new(vec![(PLACE, left, ALLOW)]), true);
            let mut denied = [0; 2];
            let mut ask = |rules: &[_]| {
                let answer = Providers::new(rules).may_area(PLACE, place, &mut denied);
                (answer, denied)
            };
            let all = [u64::MAX; 2];
            assert_eq!(ask(&[bad, allowing]), (Ok(DENY), all), "{fault:?}");
            assert_eq!(ask(&[allowing, bad]), (Ok(ALLOW), [0; 2]), "{fault:?}");
            let right = [0xFF00_FF00_FF00_FF00; 2];
            assert_eq!(ask(&[half, bad]), (Ok(MIXED), right), "{fault:?}");
        }
    }
    // Without a mask, `MIXED` decides unless a provider before it did.
    let mixed = (Rules::new(vec![(PLACE, left, DENY)]), true);
    let denying = (Rules::new(vec![(PLACE, place, DENY)]), true);
    for (rules, answer) in [([mixed, denying], MIXED), ([denying, mixed], DENY)] {
        assert_eq!(
            Providers::new(&rules).may_area(PLACE, place, &mut []),
            Ok(answer)
        );
    }
}

/// Without a mask a provider without area answers is asked for up to 4096 blocks only, with
/// one for each block that is still open.
#[test]
fn blocks_are_asked_one_by_one_up_to_the_limits() {
    let wide = area([0, 0, 0], [15, 16, 15]);
    let section = area([0, 0, 0], [15, 15, 15]);
    let rules = Rules::new(vec![(BREAK, section, DENY)]);
    let providers = Providers::new(&[(rules, false)]);
    assert_eq!(providers.may_area(EDIT, wide, &mut []), Ok(MIXED));
    assert_eq!(rules.asked(), 0);
    assert_eq!(providers.may_area(EDIT, section, &mut []), Ok(DENY));
    assert_eq!(rules.asked(), 4096, "PLACE changes nothing any more");
    assert_eq!(providers.may_area(EDIT, wide, &mut [0; 68]), Ok(MIXED));
    assert_eq!(rules.asked(), 4096 + 256 + 256, "PLACE for the open blocks");

    // Nobody protects anything.
    let nobody = Providers::new(&[]);
    let world = area([i32::MIN; 3], [i32::MAX; 3]);
    assert_eq!(nobody.may_area(EDIT, world, &mut []), Ok(ALLOW));
    let mut denied = [u64::MAX; 64];
    assert_eq!(nobody.may_area(EDIT, section, &mut denied), Ok(ALLOW));
    assert_eq!(denied, [0; 64]);
}

#[test]
fn a_malformed_question_is_refused() {
    let providers = Providers::new(&[(Rules::new(Vec::new()), true)]);
    let section = area([0, 0, 0], [15, 15, 15]);
    let invalid = Err(status::INVALID_ARGUMENT);
    for action in [0, INTERACT, EDIT + 1] {
        assert_eq!(providers.may_area(action, section, &mut []), invalid);
    }
    for axis in 0..3 {
        let mut min = [0; 3];
        min[axis] = 1;
        assert_eq!(
            providers.may_area(EDIT, area(min, [0; 3]), &mut []),
            invalid
        );
    }
    for words in [1, 63, 65] {
        let mut denied = vec![0; words];
        assert_eq!(providers.may_area(EDIT, section, &mut denied), invalid);
    }
    let column = area([0, 0, 0], [15, 511, 15]);
    let mut denied = vec![0; 2048];
    assert_eq!(providers.may_area(EDIT, column, &mut denied), Ok(ALLOW));
    for max in [[15, 512, 15], [i32::MAX; 3]] {
        let large = area([0, 0, 0], max);
        assert_eq!(
            providers.may_area(EDIT, large, &mut denied),
            Err(status::LIMIT)
        );
    }
    // 2^96 blocks do not wrap into a small box.
    let world = area([i32::MIN; 3], [i32::MAX; 3]);
    assert_eq!(
        providers.may_area(EDIT, world, &mut [0]),
        Err(status::LIMIT)
    );
    // `may` knows neither the action nor the answer of areas.
    let refused = providers.asker().may(&ProtectionQuery {
        size: size_of::<ProtectionQuery>(),
        action: EDIT,
        player: Uuid::from_u128(0),
        world: WORLD,
        pos: section.min,
        target: Uuid::from_u128(0),
    });
    assert_eq!(refused.map_err(|e| e.code), Err(status::INVALID_ARGUMENT));
}

#[test]
fn area_answers_live_as_long_as_their_provider() {
    let place = area([0, 0, 0], [31, 31, 31]);
    let rules = Rules::new(vec![(PLACE, place, DENY)]);
    let freed = || rules.freed.load(Ordering::Relaxed);
    let providers = Providers::new(&[(rules, false)]);
    let ask = || providers.may_area(PLACE, place, &mut []);
    assert_eq!(ask(), Ok(MIXED), "too large to ask per block");
    providers.register_area(0, rules).unwrap();
    assert_eq!(ask(), Ok(DENY));
    providers.register_area(0, rules).unwrap();
    assert_eq!((ask(), freed()), (Ok(DENY), 1), "replaced");
    providers.register(0, rules);
    assert_eq!((ask(), freed()), (Ok(MIXED), 2), "a new provider");

    providers.register_area(0, rules).unwrap();
    providers.call(0).protection_unregister().unwrap();
    assert_eq!((ask(), freed()), (Ok(ALLOW), 3));
    let refused = providers.register_area(0, rules).map_err(|e| e.code);
    assert_eq!(refused, Err(status::DENIED));
    assert_eq!(freed(), 3, "refused data stays the plugin's");

    providers.register(0, rules);
    providers.register_area(0, rules).unwrap();
    providers.host.inner.unload(&providers.plugins[0]);
    assert_eq!((ask(), freed()), (Ok(ALLOW), 4), "disabled");
}

/// Background threads ask at once, with providers of both kinds, while one of these registers
/// its area answers again and again: each answer is whole and right.
#[test]
fn threads_ask_at_once() {
    const TOP: i32 = if cfg!(miri) { 0 } else { 63 };
    const ASKERS: usize = if cfg!(miri) { 3 } else { 8 };
    const ROUNDS: usize = if cfg!(miri) { 2 } else { 10 };
    let column = area([0, 0, 0], [15, TOP, 15]);
    let left = area([0, 0, 0], [7, TOP, 15]);
    let front = area([0, 0, 0], [15, TOP, 3]);
    let first = Rules::new(vec![(PLACE, left, DENY), (BREAK, left, ALLOW)]);
    let second = Rules::new(vec![(PLACE, front, DENY), (BREAK, front, DENY)]);
    let providers = Providers::new(&[(first, true), (second, false)]);
    let expected = [PLACE, BREAK, EDIT].map(|a| (a, one_by_one(&providers, a, column)));
    let done = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let askers: Vec<_> = (0..ASKERS)
            .map(|_| {
                threads.spawn(|| {
                    let mut denied = vec![0; volume(column) / 64];
                    for _ in 0..ROUNDS {
                        for (action, (mask, whole)) in &expected {
                            let answer = providers.may_area(*action, column, &mut denied);
                            assert_eq!(answer, Ok(*whole));
                            assert_eq!(&denied, mask);
                        }
                    }
                })
            })
            .collect();
        threads.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                providers.register_area(0, first).unwrap();
            }
        });
        let ended: Vec<_> = askers.into_iter().map(|a| a.join().is_ok()).collect();
        done.store(true, Ordering::Relaxed);
        assert_eq!(ended, [true; ASKERS]);
    });
}
