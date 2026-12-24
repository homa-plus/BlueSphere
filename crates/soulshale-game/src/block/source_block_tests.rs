//! The block that spreads or lights a fire, as the plugins' events name it (Bukkit's
//! `BlockSpreadEvent.getSource` and `BlockIgniteEvent.getIgnitingBlock`).

use std::sync::{Arc, Mutex};

use soulshale_base::BlockPos;
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::ids;

use super::{fire, growth, spread};
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentLevel, Place};
use crate::level::tests::flat_level;
use crate::level::{Level, update};

/// The block changes and fires asked for: kind, block, source.
#[derive(Default)]
struct Seen(Mutex<Vec<(EventKind, BlockPos, Place)>>);

impl GameHooks for Seen {
    fn wants(&self, kind: EventKind) -> bool {
        matches!(
            kind,
            EventKind::BlockSpread | EventKind::BlockGrow | EventKind::BlockIgnite
        )
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        assert!(event.kind != EventKind::BlockIgnite || event.flags & 1 != 0);
        let seen = (event.kind, event.pos, event.from);
        self.0.lock().unwrap().push(seen);
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        self.event(HookWorld::of(lent.level), event);
    }
}

const POS: BlockPos = BlockPos::new(4, -56, 4);

/// The first event of `tick`, repeated until one comes.
fn first(level: &mut Level, tick: impl Fn(&mut Level)) -> (EventKind, BlockPos, Place) {
    let hooks = Arc::new(Seen::default());
    level.set_hooks(hooks.clone());
    for _ in 0..10_000 {
        tick(level);
        if let Some(seen) = hooks.0.lock().unwrap().first() {
            return *seen;
        }
    }
    panic!("no event");
}

fn from(pos: BlockPos) -> Place {
    Place::at(crate::game_events::center(pos))
}

#[test]
fn plants_name_the_block_they_spread_from() {
    let mut level = flat_level();
    let vines = ids::WEEPING_VINES.default_state();
    level.set_block(POS, vines, update::CLIENTS);
    let seen = first(&mut level, |level| {
        growth::growing_plant_head_random_tick(level, vines, POS);
    });
    assert_eq!(seen, (EventKind::BlockSpread, POS.below(), from(POS)));

    let mushroom = ids::BROWN_MUSHROOM.default_state();
    level.set_block(POS, mushroom, update::CLIENTS);
    for x in -4..=4 {
        for z in -4..=4 {
            let ground = POS.offset(x, -1, z);
            level.set_block(ground, ids::MYCELIUM.default_state(), update::CLIENTS);
        }
    }
    let (kind, pos, source) = first(&mut level, |level| {
        spread::mushroom_random_tick(level, mushroom, POS);
    });
    assert_eq!((kind, source), (EventKind::BlockSpread, from(POS)));
    assert_ne!(pos, POS);
}

/// As on Paper the first amethyst bud spreads from its block and the later stages grow.
#[test]
fn amethyst_spreads_once_and_then_grows() {
    let mut level = flat_level();
    let budding = ids::BUDDING_AMETHYST.default_state();
    level.set_block(POS, budding, update::CLIENTS);
    let tick = |level: &mut Level| growth::budding_amethyst_random_tick(level, budding, POS);
    let (kind, bud, source) = first(&mut level, tick);
    assert_eq!((kind, source), (EventKind::BlockSpread, from(POS)));
    assert!(level.block(bud).is(ids::SMALL_AMETHYST_BUD));
    let hooks = Arc::new(Seen::default());
    level.set_hooks(hooks.clone());
    while !level.block(bud).is(ids::AMETHYST_CLUSTER) {
        tick(&mut level);
    }
    let seen = hooks.0.lock().unwrap();
    let grown = seen.iter().filter(|e| e.1 == bud);
    assert_eq!(
        grown.map(|e| e.0).collect::<Vec<_>>(),
        [EventKind::BlockGrow; 3]
    );
}

#[test]
fn lava_names_itself_as_the_source_of_its_fire() {
    let mut level = flat_level();
    // Fire spreads near players only.
    let at = crate::game_events::center(POS.offset(3, 0, 0));
    super::spawner_tests::add_player(&mut level, at, soulshale_config::GameMode::Creative);
    let lava = ids::LAVA.default_state();
    level.set_block(POS, lava, update::CLIENTS);
    for x in -1..=1 {
        for z in -1..=1 {
            let at = POS.offset(x, 0, z);
            if at != POS {
                level.set_block(at, ids::OAK_PLANKS.default_state(), update::CLIENTS);
            }
        }
    }
    let (kind, _, source) = first(&mut level, |level| {
        fire::lava_random_tick(level, POS, lava.fluid_state());
    });
    assert_eq!((kind, source), (EventKind::BlockIgnite, from(POS)));
}
