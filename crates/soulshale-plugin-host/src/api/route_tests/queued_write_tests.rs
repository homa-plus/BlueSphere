//! Writes that wait in a world's queue: what the plugin reads meanwhile, and which later writes
//! wait behind them.

use soulshale_abi::Uuid;
use soulshale_abi::inventories::{Holder, holder};

use super::*;
use crate::api::write_behind::{Aspect, Seen, overlay};

/// A callback that holds the plugin's lock writes into and reads from a world whose owner
/// waits for that lock with the view of its step: the write waits in that world's queue (W),
/// answered at once; a read the view cannot make would need the whole world, which the owner
/// cannot lend before the lock is free, so it is refused and counted instead of hanging.
#[test]
fn a_world_waiting_for_the_lock_queues_writes_and_counts_what_it_cannot_serve() {
    let mut server = Server::default();
    server.slots.push((OTHER.index, Slot::new("other")));
    let (_host, plugin, server) = host_with(server);
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let holder = thread_token();
    let free = AtomicBool::new(false);
    let checks = AtomicU64::new(0);
    let (wakers, waker_of_b) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let owner = scope.spawn(|| {
            let slot = &server.slots[0].1;
            let _owned = slot.own();
            let mut step = Step {
                handle: OTHER,
                behind: &behind,
            };
            let world: &mut dyn World = &mut step;
            slot.hold(world, false, || {
                wakers.send(waker()).expect("send");
                owner_wait_for(Wait::PluginLock, Some(holder), || {
                    checks.fetch_add(1, Ordering::AcqRel);
                    free.load(Ordering::Acquire).then_some(())
                });
            });
        });
        // A failed assertion below still ends the owner's wait, so the test fails instead of
        // hanging in the scope's join.
        let release = Free(&free, waker_of_b.recv().expect("waker"));
        let mut ctx = CallCtx::new(None, &plugin);
        let pos = BlockPos { x: 1, y: 2, z: 3 };
        let block = Subject::Block(OTHER, pos);
        let queued = on_owner_or_queue(&mut ctx, &block, port_write, |_, _| {
            let write: QueuedWrite = Box::new(|_| Ok(()));
            let seen = vec![(Aspect::block(pos), Seen::Block(7))];
            Ok(((), (None, seen, write)))
        });
        assert!(queued.is_ok());
        assert!(behind.is_pending());
        // Its next read of that world has the write.
        let mut state = None;
        let read = read_on_owner(&mut ctx, &block, |w| {
            state = overlay::block(w, OTHER, pos).transpose()?;
            Ok(())
        });
        assert!(read.is_ok());
        assert_eq!(state, Some(7));
        // The owner leaves the lend of its view and is back in its wait for the lock: a request
        // it saw while still lending would be declined as a wait cycle instead.
        let seen = checks.load(Ordering::Acquire);
        soulshale_handover::end_leases();
        release.1.wake();
        while checks.load(Ordering::Acquire) == seen {
            std::thread::yield_now();
        }
        let read = read_on_owner(&mut ctx, &Subject::World(OTHER), |w| Err(w.missing_write()));
        assert_eq!(read.map_err(|e| e.code), Err(status::WRONG_OWNER));
        assert_eq!(plugin.gate.lock_holder.load(Ordering::Relaxed), 1);
        drop(release);
        owner.join().expect("owner");
    });
}

/// A write over a slot a queued write changes waits behind it, also when the view could make it at
/// once: the older one would apply over it. A write to another slot of the holder does not.
#[test]
fn a_write_over_a_slot_that_waits_is_queued_behind() {
    let (_host, plugin, _server) = host_with(Server::default());
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let mut step = Step {
        handle: OTHER,
        behind: &behind,
    };
    let mut ctx = CallCtx::new(Some(&mut step), &plugin);
    let pos = BlockPos { x: 1, y: 2, z: 3 };
    let chest = Holder {
        size: abi::size_of::<Holder>(),
        kind: holder::BLOCK,
        entity: Uuid::from_u128(0),
        pos,
        world: OTHER,
        container: 0,
    };
    let block = Subject::Block(OTHER, pos);
    let mut set_slot = |slot: u32, writable: bool| {
        let mut at_once = false;
        let write = |_: &mut dyn World| {
            at_once = writable;
            if writable {
                Ok(())
            } else {
                Err(Error::wrong_owner())
            }
        };
        let result = on_owner_or_queue(&mut ctx, &block, write, |_, _| {
            let write: QueuedWrite = Box::new(|_| Ok(()));
            let seen = vec![(Aspect::HolderSlot((&chest).into(), slot), Seen::Block(7))];
            Ok(((), (None, seen, write)))
        });
        assert!(result.is_ok());
        at_once
    };
    assert!(set_slot(0, true));
    assert!(!set_slot(0, false));
    assert!(!set_slot(0, true));
    assert!(set_slot(1, true));
}
