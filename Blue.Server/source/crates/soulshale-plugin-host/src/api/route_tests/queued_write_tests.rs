//! Writes that wait in a world's queue: what the plugin reads meanwhile, and which later writes
//! wait behind them.

use soulshale_abi::Uuid;
use soulshale_abi::inventories::{Holder, holder};

use super::*;
use crate::api::write_behind::{Aspect, Carried, Seen, Take, overlay};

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

/// A slot of a player and one of a chest, each with what it holds (a stack's handle names its item).
/// Only the whole world writes the chest.
struct TwoSlots<'a> {
    held: &'a Arc<CheckedMutex<[abi::ItemStack; 2]>>,
    whole: bool,
}

impl TwoSlots<'_> {
    fn at(&self, take: &Take) -> Option<abi::ItemStack> {
        let Take::Slots(at, ..) = take else {
            return None;
        };
        Some(self.held.lock().expect("slots")[usize::from(at.kind == holder::BLOCK)])
    }
}

impl Owned for TwoSlots<'_> {
    fn handle(&self) -> WorldHandle {
        WORLD
    }

    fn owns(&self, _: &Subject) -> bool {
        true
    }

    fn writes_now(&self, subject: &Subject) -> bool {
        self.whole || matches!(subject, Subject::Entity(_))
    }

    fn stamp(&self, take: &Take) -> Option<u64> {
        self.at(take)
    }

    fn stack_stamp(&self, stack: abi::ItemStack) -> Option<u64> {
        Some(stack)
    }

    fn carried(&self, take: &Take) -> Option<Vec<Carried>> {
        let stack = self.at(take)?;
        Some(self.carried_by(&abi::inventories::SlotContent {
            item: 0,
            count: 0,
            stack,
        }))
    }

    fn carried_by(&self, content: &abi::inventories::SlotContent) -> Vec<Carried> {
        let item = Carried {
            name: content.stack.to_string(),
            data: None,
            count: 1,
        };
        let empty = content.stack == abi::item_stack::EMPTY;
        (!empty).then_some(item).into_iter().collect()
    }
}

no_functions!(TwoSlots<'_>);

/// A handler moves a stack from a player's slot to a chest. An apply point that has only the
/// player makes neither write without the other: the game may still fill the chest's slot, which
/// drops both, and the stack stays where it was. A clear alone is made at once.
#[test]
fn a_move_to_a_place_out_of_reach_is_made_whole_or_not_at_all() {
    const NONE: abi::ItemStack = abi::item_stack::EMPTY;
    const DIAMOND: abi::ItemStack = 5;
    const STONE: abi::ItemStack = 6;
    let args = CallArgs::new(Arc::new(Server::default()));
    let player = Holder {
        size: abi::size_of::<Holder>(),
        kind: holder::ENTITY,
        entity: Uuid::from_u128(7),
        pos: BlockPos { x: 0, y: 0, z: 0 },
        world: WORLD,
        container: 0,
    };
    let chest = Holder {
        kind: holder::BLOCK,
        entity: Uuid::from_u128(0),
        ..player
    };
    // Whether the handler puts the stack into the chest, whether the game fills the chest's slot
    // meanwhile, what both hold after the apply point with the player, and in the end.
    for (moves, filled, early, end) in [
        (false, false, [NONE, NONE], [NONE, NONE]),
        (true, false, [DIAMOND, NONE], [NONE, DIAMOND]),
        (true, true, [DIAMOND, NONE], [DIAMOND, STONE]),
    ] {
        let held = Arc::new(CheckedMutex::new("slots", [DIAMOND, NONE]));
        let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
        let mut step = TwoSlots {
            held: &held,
            whole: false,
        };
        let writes = [(player, 0, NONE), (chest, 1, DIAMOND)];
        for (at, slot, stack) in writes.into_iter().take(1 + usize::from(moves)) {
            let own = Arc::clone(&held);
            let write: QueuedWrite = Box::new(move |w| {
                if !w.writes_now(&Subject::from(&at)) {
                    return Err(Error::wrong_owner());
                }
                own.lock().expect("slots")[slot] = stack;
                Ok(())
            });
            let stack = args.stack(stack).expect("a copy");
            let seen = vec![(Aspect::HolderSlot((&at).into(), 0), Seen::Stack(stack))];
            let take = Some(Take::Slots(at, 0, 1));
            behind
                .queue(&step, Subject::from(&at), "", (take, seen, write))
                .expect("queued");
        }
        behind.apply_to_player(&mut step, player.entity);
        assert_eq!(*held.lock().expect("slots"), early);
        if filled {
            held.lock().expect("slots")[1] = STONE;
        }
        step.whole = true;
        behind.apply(&mut step, true, None);
        assert_eq!(*held.lock().expect("slots"), end);
        assert!(!behind.is_pending());
    }
}
