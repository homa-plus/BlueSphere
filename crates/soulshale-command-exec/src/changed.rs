//! What plugins read of the players of other worlds after a command between the ticks changed
//! them ([`CommandFrame::player_changed`](crate::CommandFrame::player_changed)).

use std::sync::Arc;

use soulshale_command::{ArgValue, Parsed};

use crate::source::{CommandSource, SourceKind};
use crate::syntax::CommandId;
use crate::{Env, engine, select};

/// A line whose players the server publishes again once it ran.
#[derive(Debug)]
pub struct Changing {
    parsed: Arc<Parsed<CommandId>>,
    source: CommandSource,
}

impl Changing {
    /// `None` when nobody reads players of other worlds, `line` cannot change what they read or a
    /// command block runs it: its world publishes its players when that tick ends.
    pub fn of(line: &engine::Line, source: &CommandSource, env: &Env<'_>) -> Option<Self> {
        let block = matches!(source.kind, SourceKind::CommandBlock(_));
        (!block && changes_players(line.parsed.command) && env.frame.players_read_elsewhere()).then(
            || Self {
                parsed: Arc::clone(&line.parsed),
                source: source.clone(),
            },
        )
    }

    /// Publishes the players the line may have changed, in the worlds at hand: those it names, else
    /// all, so that it costs no more than the command's own selection. A world not at hand does so
    /// when it runs its part.
    pub fn publish(&self, env: &Env<'_>) {
        if let Some(players) = self.named(env) {
            for uuid in players {
                publish(env, Some(uuid));
            }
        } else {
            publish(env, None);
        }
    }

    /// The players of a line that names each of them (a name, a UUID, `@s` or the source); `None`
    /// for one that selects them or runs other commands.
    fn named(&self, env: &Env<'_>) -> Option<Vec<u128>> {
        let parsed = &self.parsed;
        if !parsed.stages.is_empty() || runs_others(parsed.command) {
            return None;
        }
        let mut players: Vec<u128> = self.source.uuid().into_iter().collect();
        for arg in parsed.args.iter() {
            let ArgValue::Entity(selector) = &arg.value else {
                continue;
            };
            if let Some(uuid) = selector.uuid {
                players.push(uuid);
            } else if selector.player_name.is_some() {
                let found = select::select_unnamed(selector, &self.source, env);
                players.extend(found.iter().map(|t| t.uuid));
            } else if !selector.current_entity {
                return None;
            }
        }
        Some(players)
    }
}

fn publish(env: &Env<'_>, player: Option<u128>) {
    env.frame.player_changed(env.level, env.world, player);
    for (world, level) in env.other_levels() {
        env.frame.player_changed(&level, world, player);
    }
}

/// Commands that run others or change players they do not name.
fn runs_others(command: CommandId) -> bool {
    matches!(
        command,
        CommandId::Advancement { .. }
            | CommandId::DefaultGameMode
            | CommandId::Function
            | CommandId::FunctionWithArguments
            | CommandId::FunctionWith
            | CommandId::FunctionWithPath
    )
}

/// Whether `command` may change what a world publishes of its players at once
/// (`soulshale_game::presence::PlayerValues`). Plugins publish what their own commands write.
fn changes_players(command: CommandId) -> bool {
    runs_others(command)
        || matches!(
            command,
            CommandId::GameModeSelf
                | CommandId::GameModeTargets
                | CommandId::KillSelf
                | CommandId::KillTargets
                | CommandId::TeleportToLocation
                | CommandId::TeleportToEntity
                | CommandId::TeleportTargetsToLocation
                | CommandId::TeleportTargetsToEntity
                | CommandId::SpreadPlayers
                | CommandId::Rotate
                | CommandId::RideMount
                | CommandId::RideDismount
                | CommandId::Damage
                | CommandId::EffectClear
                | CommandId::EffectGive { .. }
                | CommandId::Attribute(_)
                | CommandId::Experience { .. }
                | CommandId::Spectate
        )
}
