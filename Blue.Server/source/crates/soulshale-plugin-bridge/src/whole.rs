//! The world of a plugin's command. A command runs inside a step of its world, where only the
//! level is lent, not what the server keeps beside it ([`PluginPorts`]). Its calls run on the
//! level as a task's do ([`PluginWorld`]); those that need the rest of the world answer
//! `WRONG_OWNER` before they change anything and wait for the end of the step.

use std::sync::Arc;

use soulshale_abi::{Status, Uuid, status};
use soulshale_command_exec::{CommandFrame, LevelPorts, Parts};
#[cfg(doc)]
use soulshale_game::hooks::LentPlay;
use soulshale_game::hooks::{DamageWorld, HookWorld, Stand};
use soulshale_game::level::Level;
use soulshale_game::player::Connection;
#[cfg(doc)]
use soulshale_plugin_host::api::write_behind::WriteBehind;
use soulshale_plugin_host::api::{Owned, Subject, World};
use soulshale_server_state::WorldId;

use super::{Hooks, LevelView, PluginFrame, PluginLevel, PluginPorts, PluginWorld};

/// The level of a running command with the server's frame.
struct CommandLevel<'a> {
    level: &'a mut Level,
    id: WorldId,
    dimension: String,
    frame: &'a dyn PluginFrame,
}

impl LevelPorts for CommandLevel<'_> {
    fn id(&self) -> WorldId {
        self.id
    }

    fn dimension(&self) -> &str {
        &self.dimension
    }

    fn level(&self) -> &Level {
        self.level
    }

    fn level_mut(&mut self) -> &mut Level {
        self.level
    }

    fn frame(&self) -> &dyn CommandFrame {
        self.frame.commands()
    }

    fn level_and_frame(&mut self) -> (&mut Level, &dyn CommandFrame) {
        (self.level, self.frame.commands())
    }
}

impl PluginLevel for CommandLevel<'_> {
    fn plugin_frame(&self) -> Arc<dyn PluginFrame> {
        self.frame.plugin_arc()
    }

    fn ports(&self) -> Result<&dyn PluginPorts, Status> {
        Err(status::WRONG_OWNER)
    }

    fn ports_mut(&mut self) -> Result<&mut dyn PluginPorts, Status> {
        Err(status::WRONG_OWNER)
    }
}

impl Hooks<'_> {
    /// The view of a plugin's command that runs on `level`: it reads as an event's view, and
    /// its writes run on the whole level ([`LevelView::on_whole`]).
    pub fn command_view<'v>(
        &'v self,
        level: &'v mut Level,
        frame: &'v dyn PluginFrame,
    ) -> LevelView<'v> {
        let mut view = self.view(HookWorld::default());
        view.damage = Some(DamageWorld::Level(level));
        view.command = Some(frame);
        view
    }
}

/// The player `uuid` besides what its action holds, as the server's player list has it.
fn stand(parts: &Parts<'_>, uuid: u128) -> Option<Stand> {
    let players = &parts.roster.players;
    players.with(crate::player_list::Uuid(uuid), |entry| {
        // Nothing arrives at this end: the packets are the real connection's.
        let (_, inbound) = soulshale_protocol::inbound_queue(1);
        let mut connection = Connection::new(
            Arc::clone(&entry.sink),
            inbound,
            soulshale_base::Vec3::ZERO,
            false,
            false,
            &parts.roster.chat,
            Arc::clone(&entry.inbox),
        );
        connection.presence = Arc::clone(&entry.presence);
        Stand {
            profile: entry.info.profile.clone(),
            connection,
        }
    })
}

impl LevelView<'_> {
    /// Runs `f` on the whole level of the view's command, after the writes that wait and that the
    /// level can make; false when the view is not one, or while one still waits that moves what
    /// the player `subject` carries ([`WriteBehind::moves_items`]).
    pub(super) fn on_whole(
        &mut self,
        subject: &Subject,
        f: &mut dyn FnMut(&mut dyn World),
    ) -> bool {
        self.apply_waiting();
        if self.behind.is_some_and(|b| b.moves_items(subject)) {
            return false;
        }
        self.on_level(f)
    }

    /// Runs `f` on the whole level of an event whose site can let go of all of it: the acting
    /// player stands in the level meanwhile ([`LentPlay::stand_in`]). The writes that wait and
    /// that the level can make come first. False, with nothing done, where the site holds a
    /// part (or at an apply point in the middle of a step), or while a write still waits that
    /// moves what an acting player carries.
    pub(super) fn on_standing(&mut self, f: &mut dyn FnMut(&mut dyn World)) -> bool {
        let (Some(behind), Ok(id)) = (self.behind, u16::try_from(self.id).map(WorldId)) else {
            return false;
        };
        let Some(frame) = self.stacks.frame.get().and_then(std::sync::Weak::upgrade) else {
            return false;
        };
        let parts = frame.parts();
        let mut stands = |uuid| stand(&parts, uuid);
        let mut done = false;
        let mut run = |level: &mut Level| {
            let acting = level.entities.standing_players();
            let mut level = CommandLevel {
                level,
                id,
                dimension: parts.world.dimensions.name_or_overworld(id).to_owned(),
                frame: &*frame,
            };
            let mut world = PluginWorld(&mut level, &*frame);
            world.apply_waiting();
            let waits = |uuid| behind.moves_items(&Subject::Entity(Uuid::from_u128(uuid)));
            if !acting.into_iter().any(waits) {
                f(&mut world);
                done = true;
            }
        };
        let stood = if self.play().is_some() {
            self.play_mut()
                .is_some_and(|play| play.stand_in(&mut stands, &mut run))
        } else if let Some(DamageWorld::Level(level)) = &mut self.damage {
            level.stand_in(&mut stands, &mut run)
        } else {
            false
        };
        stood && done
    }

    /// Runs `f` on the level of the view's command; false when the view is not one.
    pub(super) fn on_level(&mut self, f: &mut dyn FnMut(&mut dyn World)) -> bool {
        let Some(frame) = self.command else {
            return false;
        };
        let (Ok(id), Some(DamageWorld::Level(level))) =
            (u16::try_from(self.id).map(WorldId), &mut self.damage)
        else {
            return false;
        };
        let dimensions = &frame.parts().world.dimensions;
        let mut level = CommandLevel {
            level,
            id,
            dimension: dimensions.name_or_overworld(id).to_owned(),
            frame,
        };
        f(&mut PluginWorld(&mut level, frame));
        true
    }
}
