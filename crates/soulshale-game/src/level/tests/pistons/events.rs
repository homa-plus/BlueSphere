//! What `BLOCK_PISTON` names, against what the piston then moves.

use super::*;

#[test]
fn piston_event_names_the_moved_blocks_and_lends_the_level() {
    let mut level = level();
    let hooks = std::sync::Arc::new(super::super::hook_reads::Reads::default());
    level.set_hooks(hooks.clone());
    level.set_block_and_update(at(0), piston(ids::PISTON, Direction::East));
    level.set_block_and_update(at(1), ids::STONE.default_state());
    level.set_block_and_update(BlockPos::new(0, Y, 1), ids::REDSTONE_BLOCK.default_state());
    run(&mut level, 4);
    let seen = hooks.seen(crate::hooks::EventKind::BlockPiston);
    let (state, text) = seen.first().expect("piston event");
    assert!(state.is_some_and(|s| s.is(ids::PISTON)), "{state:?}");
    assert_eq!(text, &format!("1,{Y},0"));
}

/// A sticky piston in the air extends into `front`, `then` goes to the block behind its
/// head, and it retracts after `ticks`: the blocks its retract event named and those that
/// moved, by their place before.
fn retract(
    front: &[(BlockPos, BlockState)],
    then: Option<BlockState>,
    ticks: usize,
    keep_extended: bool,
) -> (String, String, Level) {
    let mut level = level();
    let hooks = std::sync::Arc::new(super::super::hook_reads::Reads {
        keep_extended,
        ..Default::default()
    });
    level.set_hooks(hooks.clone());
    let base = BlockPos::new(0, Y + 5, 0);
    level.set_block_and_update(base, piston(ids::STICKY_PISTON, Direction::East));
    for &(pos, state) in front {
        level.set_block_and_update(pos, state);
    }
    let power = BlockPos::new(0, Y + 5, 1);
    level.set_block_and_update(power, ids::REDSTONE_BLOCK.default_state());
    run(&mut level, ticks);
    if let Some(state) = then {
        level.set_block_and_update(BlockPos::new(2, Y + 5, 0), state);
    }
    let around = || {
        (1..=4).flat_map(|x| {
            (4..=7).flat_map(move |y| (-1..=1).map(move |z| BlockPos::new(x, Y + y, z)))
        })
    };
    let before: Vec<_> = around().map(|p| (p, level.block(p))).collect();
    level.set_block_and_update(power, BlockState::AIR);
    run(&mut level, 4);
    let moved: Vec<_> = before
        .iter()
        .filter(|(p, s)| {
            !s.is_air()
                && !s.is(ids::PISTON_HEAD)
                && !s.is(ids::MOVING_PISTON)
                && level.block(*p) != *s
        })
        .map(|(p, _)| *p)
        .collect();
    let seen = hooks.seen(crate::hooks::EventKind::BlockPiston);
    assert_eq!(seen.len(), 2, "one event each: {seen:?}");
    let mut named: Vec<_> = crate::hooks::parse_positions(&seen[1].1).collect();
    named.sort_by_key(|p| (p.x, p.y, p.z));
    let text = |list: &[BlockPos]| crate::hooks::positions_text(list.iter());
    (text(&named), text(&moved), level)
}

#[test]
fn retract_event_names_exactly_the_pulled_blocks() {
    let pos = |x: i32, y: i32| BlockPos::new(x, Y + y, 0);
    let stone = ids::STONE.default_state();
    let slime = ids::SLIME_BLOCK.default_state();
    let one = format!("2,{},0", Y + 5);
    let (named, moved, _) = retract(&[(pos(1, 5), stone)], None, 4, false);
    assert_eq!((named, moved), (one.clone(), one.clone()));
    let line = [(pos(1, 5), slime), (pos(1, 6), stone)];
    let (named, moved, _) = retract(&line, None, 4, false);
    let two = format!("{one};2,{},0", Y + 6);
    assert_eq!((named, moved), (two.clone(), two));
    // Nothing to pull, blocks that do not come along, and a piston that lets go of the
    // block it still pushes.
    let glazed = ids::WHITE_GLAZED_TERRACOTTA.default_state();
    for then in [
        BlockState::AIR,
        ids::OBSIDIAN.default_state(),
        glazed,
        ids::CHEST.default_state(),
    ] {
        let (named, moved, _) = retract(&[(pos(1, 5), stone)], Some(then), 4, false);
        assert_eq!((named.as_str(), moved.as_str()), ("", ""), "{then:?}");
    }
    let (named, _, level) = retract(&[(pos(1, 5), stone)], None, 1, false);
    assert_eq!(named, "");
    assert!(level.block(pos(2, 5)).is(ids::STONE));
    assert!(level.block(pos(1, 5)).is_air());
}

#[test]
fn cancelled_retract_leaves_the_piston_extended() {
    let pos = |x: i32| BlockPos::new(x, Y + 5, 0);
    let front = [(pos(1), ids::STONE.default_state())];
    let (named, moved, level) = retract(&front, None, 4, true);
    assert_eq!((named, moved), (format!("2,{},0", Y + 5), String::new()));
    assert!(level.block(pos(0)).flag(EXTENDED));
    assert!(level.block(pos(1)).is(ids::PISTON_HEAD));
    assert!(level.block(pos(2)).is(ids::STONE));
}
