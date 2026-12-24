//! Plugins on the threads of different worlds that call each other's functions
//! (`soulshale.interop`): whoever waits lends its world, nothing hangs, a call that ended busy
//! did not run, and one that did made way for another one.

use soulshale_abi::interop::interop_status;

use super::{
    AtomicU64, CallCtx, FOURTH, OTHER, Ordering, SerialLock, Subject, THIRD, Turn, WorldHandle,
    plugin_named, read_on_owner, server_of, slot_world, status, worlds_in_turn,
};
use crate::interop::tests::{NESTED, call, offer_run};
use crate::{Arc, RUNNING, context};

const ROUNDS: usize = if cfg!(miri) { 2 } else { 64 };

/// Every world runs a handler of a serialized plugin of its own, which calls the function of
/// the next world's plugin; that one reads the world it is called from and asks the others.
#[test]
fn plugins_of_worlds_in_a_circle_call_each_other() {
    for worlds in [&[OTHER, THIRD][..], &[OTHER, THIRD, FOURTH]] {
        for flags in [0, NESTED] {
            let (host, _plugin, server) = server_of(worlds);
            host.inner.phase.store(RUNNING, Ordering::Release);
            let ran = Arc::new(AtomicU64::new(0));
            let answered = AtomicU64::new(0);
            let of = |world: WorldHandle| {
                let place = worlds.iter().position(|w| w.index == world.index);
                place.expect("a world of the test")
            };
            let plugins: Vec<_> = ["first", "second", "third"][..worlds.len()]
                .iter()
                .map(|id| plugin_named(&host, id, Some(SerialLock::default())))
                .collect();
            let numbers: Vec<u64> = plugins
                .iter()
                .map(|plugin| {
                    let ran = Arc::clone(&ran);
                    let worlds = worlds.to_vec();
                    offer_run(&host, plugin, flags, move |ctx, _| {
                        ran.fetch_add(1, Ordering::Relaxed);
                        // SAFETY: the context of the running call.
                        let mut held = unsafe { context::ctx(ctx) }.expect("a live context");
                        let own = held.world.as_ref().expect("the caller's").handle();
                        let read = read_on_owner(&mut held, &Subject::World(own), |_| Ok(()));
                        assert!(read.is_ok(), "{own:?}: {read:?}");
                        // A world whose thread waits deep in other calls cannot lend it: as in
                        // an event handler that is an answer, never a wait.
                        for world in &worlds {
                            let read =
                                read_on_owner(&mut held, &Subject::World(*world), |_| Ok(()));
                            let read = read.map_err(|e| e.code);
                            assert!(
                                matches!(read, Ok(()) | Err(status::WRONG_OWNER)),
                                "{read:?}"
                            );
                        }
                        (status::OK, Vec::new())
                    })
                })
                .collect();
            worlds_in_turn(&server, worlds, &|slot, behind, next, _| {
                let own = slot_world(&server, slot);
                let plugin = &plugins[of(own)];
                for _ in 0..ROUNDS {
                    let mut step = Turn::step(own, behind);
                    let mut ctx = CallCtx::new(Some(&mut step), plugin);
                    let ended = plugin.enter("a handler", None, true, &mut ctx, |ctx| {
                        match call(&host, plugin, ctx.as_raw(), numbers[of(next)]) {
                            Ok(_) => {
                                answered.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(code) => assert_eq!(code, interop_status::BUSY),
                        }
                        status::OK
                    });
                    assert_eq!(ended, status::OK);
                }
            });
            let (ran, answered) = (ran.load(Ordering::Relaxed), answered.into_inner());
            assert_eq!(ran, answered, "a call that ended busy did not run");
            let calls = (worlds.len() * ROUNDS) as u64;
            assert!(calls - ran <= ran, "{ran} of {calls} ran");
            if flags == NESTED {
                assert_eq!(ran, calls);
            }
        }
    }
}
