//! A native plugin's event handler that panicked: the plugin stays enabled, as a Bukkit plugin
//! whose listener threw, and the event it was about is cancelled, so a plugin that protects
//! something never lets an action pass because it failed.

use std::sync::PoisonError;

use soulshale_abi::events::event;
use soulshale_abi::{self as abi, status};
use soulshale_platform::time::{self, Duration, Instant};

use crate::Plugin;

/// What a handler answered that could not run, though its event needs an answer: the lock's
/// holder should have run it nested in the plugin's own call, but the plugin's state is in use
/// there (the SDK's `Serialized`). Only within the host.
pub(crate) const UNDECIDED: abi::Status = abi::Status::MAX;

/// The kind of [`Panics`] for functions other plugins call.
const FUNCTION: u32 = u32::MAX;

/// How often the console tells of a handler that keeps panicking.
const REPEAT: Duration = Duration::from_secs(60);

/// The cancellable events a failed handler does not cancel, because that would not deny an
/// action but do harm of its own.
const LEFT_ALONE: &[u32] = &[
    // The player would stay.
    event::PLAYER_KICK,
    // The operator's and the server's own work.
    event::SERVER_COMMAND,
    event::SERVER_RESTART_SCHEDULE,
    event::SERVER_BACKUP_START,
    event::SERVER_LIST_PING,
    event::WORLD_PREGEN_START,
    event::WORLD_UNLOAD,
    // Items, a life, progress or a part of the world would be lost for good.
    event::ENTITY_SPAWN,
    event::ENTITY_DROP_ITEM,
    event::ENTITY_RESURRECT,
    event::PROJECTILE_LAUNCH,
    event::BLOCK_DROP,
    event::BLOCK_DISPENSE_LOOT,
    event::LOOT_GENERATE,
    event::DRAGON_EGG_FORM,
    event::STRUCTURE_GENERATE,
    event::PLAYER_ADVANCEMENT_CRITERION,
    event::PLAYER_STATISTIC,
    event::RECIPE_DISCOVER,
];

/// Whether an event of `kind` is cancelled when a native plugin's handler panicked. For a kind
/// that cannot be cancelled this changes nothing; what cancelling an event of a plugin means
/// only that plugin knows.
fn cancels(kind: u32) -> bool {
    kind < event::FIRST_CUSTOM && !LEFT_ALONE.contains(&kind)
}

/// The name of an event kind (`BLOCK_BREAK`).
fn name(kind: u32) -> &'static str {
    abi::events::LAYOUT
        .consts
        .iter()
        .filter(|c| u32::try_from(c.value) == Ok(kind))
        .find_map(|c| c.name.strip_prefix("event::"))
        .unwrap_or("a plugin's own event")
}

/// A kind of event whose handler panicked: when the console was told last, and how often it
/// panicked since.
pub(crate) type Panics = Vec<(u32, Instant, u32)>;

impl Plugin {
    /// Whether a panic in an event handler leaves it enabled: native plugins. The plugin that
    /// hosts a child decides itself what becomes of one that failed.
    pub(crate) fn survives_events(&self) -> bool {
        self.parent.is_none()
    }

    /// Tells the console of a panic in its handler of `kind`: the first at once, then once a
    /// minute with their number.
    pub(crate) fn handler_panicked(&self, kind: u32) {
        let Some(count) = self.count_panic(kind) else {
            return;
        };
        let cancelled = if cancels(kind) {
            "; what the event was about is cancelled if it can be"
        } else {
            ""
        };
        log::error!(
            "Plugin {} panicked in its handler of {} ({count}x){cancelled}. The plugin stays \
             enabled; report this to its author",
            self.id(),
            name(kind)
        );
    }

    /// [`Plugin::handler_panicked`] for a function other plugins call.
    pub(crate) fn panicked_for_others(&self) {
        if let Some(count) = self.count_panic(FUNCTION) {
            log::error!(
                "Plugin {} panicked in a function another plugin called ({count}x); the caller \
                 got an error. The plugin stays enabled; report this to its author",
                self.id()
            );
        }
    }

    /// Counts a panic of `kind`; the number to tell the console now, `None` when it was told
    /// within [`REPEAT`].
    fn count_panic(&self, kind: u32) -> Option<u32> {
        let now = time::now();
        let mut panics = self.panics.lock().unwrap_or_else(PoisonError::into_inner);
        match panics.iter_mut().find(|(k, ..)| *k == kind) {
            None => {
                panics.push((kind, now, 0));
                Some(1)
            }
            Some((_, told, since)) => {
                *since = since.saturating_add(1);
                if now.duration_since(*told) < REPEAT {
                    return None;
                }
                *told = now;
                Some(std::mem::take(since))
            }
        }
    }

    /// Whether the event of `kind` must end cancelled after a handler of the plugin answered
    /// `result`.
    pub(crate) fn fails_closed(&self, result: abi::Status, kind: u32) -> bool {
        matches!(result, status::PANICKED | UNDECIDED) && self.survives_events() && cancels(kind)
    }
}
