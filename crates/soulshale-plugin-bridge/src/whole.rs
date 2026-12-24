//! The world of a plugin's command. A command runs inside a step of its world, where only the
//! level is lent, not what the server keeps beside it ([`PluginPorts`]). Its calls run on the
//! level as a task's do ([`PluginWorld`]); those that need the rest of the world answer
//! `WRONG_OWNER` before they change anything and wait for the end of the step.

use std::sync::Arc;

use soulshale_abi::{Status, status};
use soulshale_command_exec::{CommandFrame, LevelPorts};
use soulshale_game::hooks::{DamageWorld, HookWorld};
use soulshale_game::level::Level;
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
