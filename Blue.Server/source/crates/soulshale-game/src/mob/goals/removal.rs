//! Plugin requests to remove a mob's Vanilla goals (`clear_goals`, `remove_vanilla_goals`).

use super::{NO_SLOT, Tick, Which, class_of, plugin, selector, selector_ref, stop_slot};

/// `GoalSelector.removeAllGoals` of the Vanilla goals a plugin cleared (`clear_goals`) or
/// removed by key (`remove_vanilla_goals`): the running ones stop, the locks of the others
/// move with them.
pub(super) fn clear_vanilla(t: &mut Tick<'_, '_>, which: Which) {
    let all = plugin::take_clear(t, which);
    let keys = plugin::take_removals(t, which);
    if !all && keys.is_empty() {
        return;
    }
    let mob = t.mob_ref();
    let gone: Vec<bool> = selector_ref(t, which)
        .slots
        .iter()
        .map(|s| all || class_of(mob, &s.goal).is_some_and(|c| keys.iter().any(|k| c.is(k))))
        .collect();
    let n = gone.len();
    for (i, _) in gone.iter().enumerate().filter(|(_, g)| **g) {
        if !t.exists() {
            return;
        }
        stop_slot(t, which, i);
    }
    if !t.exists() {
        return;
    }
    let mut kept = 0;
    let new_index: Vec<Option<usize>> = gone
        .iter()
        .map(|g| {
            (!g).then(|| {
                kept += 1;
                kept - 1
            })
        })
        .collect();
    let s = selector(t, which);
    let mut i = 0;
    s.slots.retain(|_| {
        i += 1;
        !gone[i - 1]
    });
    for l in &mut s.locked {
        if *l != NO_SLOT {
            let i = usize::from(*l);
            let to = if i < n {
                new_index[i]
            } else {
                Some(i - (n - kept))
            };
            *l = to.and_then(|x| u8::try_from(x).ok()).unwrap_or(NO_SLOT);
        }
    }
}
