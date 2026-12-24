//! A command line a plugin runs now in its context (`soulshale.commands.run`, Paper's
//! `dispatchCommand`): the source of its sender, the result through the source's callback.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use soulshale_protocol::text::Component;

use soulshale_command::Parsed;
use soulshale_command_exec::engine::{self, Accumulator, Callback};
use soulshale_command_exec::syntax::CommandId;
use soulshale_command_exec::{CommandSource, Env, SourceKind, select, send_error};

use soulshale_server_state::WorldId;

use crate::{PluginFrame, PluginLevel};

/// How deep commands a plugin runs from inside a running command nest.
const MAX_DEPTH: u32 = 16;

thread_local! {
    /// The plugin command runs this thread is inside of.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Who runs the line.
#[derive(Clone, Copy, Debug)]
pub enum Sender {
    /// The console: level 4 at the world spawn.
    Console,
    /// The remote console with this answer ([`soulshale_command_exec::answers`]): as the
    /// console, its feedback joins the answer (lost when no command runs there any more).
    Remote(u64),
    /// A player of the world, with its own level.
    Player(u128),
    /// Another entity of the world: level 0, no feedback.
    Entity(u128),
    /// A command block at a position: level 2.
    Block(soulshale_base::Vec3),
}

/// How a line ended.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outcome {
    /// The first word names a command the sender may use.
    pub known: bool,
    /// The line parsed (and ran).
    pub parsed: bool,
    /// The successful results.
    pub successes: i32,
    /// The sum of the result values.
    pub result: i32,
}

/// Why a line did not run.
#[derive(Debug)]
pub enum Refused {
    /// The sender is not in the world.
    NoSender,
    /// Nested deeper than [`MAX_DEPTH`].
    TooDeep,
}

/// Runs `line` now on `world` as `sender`, with no other world at hand: what `execute in`
/// sends elsewhere continues on that world later.
pub fn run(
    world: &mut dyn PluginLevel,
    global: &dyn PluginFrame,
    sender: Sender,
    line: &str,
) -> Result<Outcome, Refused> {
    let depth = DEPTH.get();
    if depth >= MAX_DEPTH {
        return Err(Refused::TooDeep);
    }
    // Paper's commands exist as soon as a plugin registers them: trees added since the tick
    // began join the tree now.
    add_late_plugin_commands(global);
    let mut source = source(&*world, global, sender).ok_or(Refused::NoSender)?;
    source.sandboxed = soulshale_plugin_host::api::calling_sandboxed();
    DEPTH.set(depth + 1);
    let outcome = run_as(world, global, &source, line);
    DEPTH.set(depth);
    Ok(outcome)
}

/// Whether `line` of `sender` on `world` names a known command and parses, for a line that runs
/// later; else the sender gets the error now. `None` for a sender no longer there.
pub fn parses(
    global: &dyn PluginFrame,
    world: WorldId,
    sender: Sender,
    line: &str,
) -> Option<Outcome> {
    add_late_plugin_commands(global);
    let source = absent_source(global, world, sender)?;
    let command = command_of(line);
    let mut outcome = Outcome::default();
    if !command.is_empty() {
        parsed(global, &source, command, &mut outcome);
    }
    Some(outcome)
}

/// The source of `sender` without its world at hand: enough to parse for it and to tell it an
/// error.
fn absent_source(
    global: &dyn PluginFrame,
    world: WorldId,
    sender: Sender,
) -> Option<CommandSource> {
    let parts = global.parts();
    let (kind, level) = match sender {
        Sender::Console => (SourceKind::Console, 4),
        Sender::Remote(answer) => {
            let out = parts.systems.answers.running(answer).unwrap_or_default();
            let level = out.level();
            (SourceKind::Rcon(out), level)
        }
        Sender::Player(uuid) => {
            let players = &parts.roster.players;
            let (name, sink) = players.with(crate::player_list::Uuid(uuid), |entry| {
                (entry.name.clone(), entry.sink.clone())
            })?;
            let level = soulshale_command_exec::permission_level(&parts, uuid);
            (SourceKind::Player { uuid, name, sink }, level)
        }
        Sender::Entity(_) => (SourceKind::Server, 0),
        Sender::Block(_) => (
            SourceKind::Server,
            soulshale_command_exec::syntax::level::GAMEMASTERS,
        ),
    };
    let spawn = parts.systems.game.spawn();
    let plugin = global.plugin_arc();
    Some(CommandSource::new(
        plugin,
        kind,
        level,
        world,
        spawn,
        (0.0, 0.0),
        None,
    ))
}

/// The command of a line, without a slash.
fn command_of(line: &str) -> &str {
    let command = line.trim();
    command.strip_prefix('/').unwrap_or(command)
}

/// Parses `command`; `outcome` tells whether it is known and parsed. Else `source` gets the
/// error.
fn parsed(
    global: &dyn PluginFrame,
    source: &CommandSource,
    command: &str,
    outcome: &mut Outcome,
) -> Option<Parsed<CommandId>> {
    let commands = global.parts().systems.commands();
    match commands.parse_command(command, source) {
        Ok(parsed) => {
            outcome.known = true;
            outcome.parsed = true;
            Some(parsed)
        }
        Err(e) => {
            outcome.known = commands.parse(command, source).nodes().next().is_some();
            send_error(source, &global.parts(), &e, command);
            None
        }
    }
}

/// Adds the command trees plugins registered since the last call and sends every player its
/// tree again; under the tree's lock, so concurrent callers add each tree once.
pub fn add_late_plugin_commands(global: &dyn PluginFrame) {
    if !global.plugin().plugins.late_commands_pending() {
        return;
    }
    {
        let mut tree = global
            .parts()
            .systems
            .commands
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(late) = global.plugin().plugins.late_command_trees() else {
            return;
        };
        let mut next = (**tree).clone();
        crate::command_tree::register(
            &mut next,
            &late,
            soulshale_command_exec::syntax::CommandId::Plugin,
        );
        soulshale_command_exec::block(&mut next, &global.parts().systems.blocked);
        *tree = Arc::new(next);
    }
    for player in global.parts().roster.players.snapshot() {
        soulshale_command_exec::listed_permissions_changed(&global.parts(), global, &player);
    }
}

fn source(
    world: &dyn PluginLevel,
    global: &dyn PluginFrame,
    sender: Sender,
) -> Option<CommandSource> {
    let id = world.id();
    let entities = world.entities();
    let at_entity = |uuid: u128| {
        let entity = entities.store.by_uuid(uuid)?;
        let e = entities.store.get(entity)?;
        let target = select::local(entities, id, entity)?;
        Some((
            e.pos(),
            (e.rot().y_rot, e.rot().x_rot),
            target.source_entity(),
        ))
    };
    match sender {
        Sender::Console | Sender::Remote(_) => {
            let (kind, level) = match sender {
                Sender::Remote(answer) => {
                    let out = global.parts().systems.answers.running(answer);
                    let out = out.unwrap_or_default();
                    let level = out.level();
                    (SourceKind::Rcon(out), level)
                }
                _ => (SourceKind::Console, 4),
            };
            Some(CommandSource::new(
                global.plugin_arc(),
                kind,
                level,
                id,
                global.parts().systems.game.spawn(),
                (0.0, 0.0),
                None,
            ))
        }
        Sender::Player(uuid) => soulshale_command_exec::player_source(
            entities,
            &global.parts(),
            global,
            entities.store.by_uuid(uuid)?,
            id,
        ),
        Sender::Entity(uuid) => {
            let (pos, rot, entity) = at_entity(uuid)?;
            Some(CommandSource::new(
                global.plugin_arc(),
                SourceKind::Server,
                0,
                id,
                pos,
                rot,
                Some(entity),
            ))
        }
        Sender::Block(pos) => Some(CommandSource::new(
            global.plugin_arc(),
            SourceKind::CommandBlock(Arc::new(soulshale_command_exec::source::BlockOutput::new(
                false,
                Component::text("@"),
            ))),
            soulshale_command_exec::syntax::level::GAMEMASTERS,
            id,
            pos,
            (0.0, 0.0),
            None,
        )),
    }
}

fn run_as(
    world: &mut dyn PluginLevel,
    global: &dyn PluginFrame,
    source: &CommandSource,
    line: &str,
) -> Outcome {
    let command = command_of(line);
    let mut outcome = Outcome::default();
    if command.is_empty() {
        return outcome;
    }
    let Some(parsed) = parsed(global, source, command, &mut outcome) else {
        return outcome;
    };
    let successes = Arc::new(AtomicI32::new(0));
    let sum = Arc::new(Accumulator::default());
    let callback = Callback::chain(
        &Callback::Count(Arc::clone(&successes)),
        &Callback::Accumulate(Arc::clone(&sum)),
    );
    let source = source.with_callback(Callback::chain(&source.callback, &callback));
    let id = world.id();
    let (level, frame) = world.level_and_frame();
    let mut env = Env {
        frame,
        level,
        global: &global.parts(),
        world: id,
        others: soulshale_command_exec::OtherLevels::none(),
    };
    let mut engine = soulshale_command_exec::functions::new_engine(&global.parts(), source.world);
    let line = engine::Line {
        parsed: Arc::new(parsed),
        signed: None,
        prepared: None,
    };
    let changing = soulshale_command_exec::Changing::of(&line, &source, &env);
    engine.queue_command(line, source, Callback::Empty);
    engine.run(&mut env);
    if let Some(changing) = changing {
        changing.publish(&env);
    }
    outcome.successes = successes.load(Ordering::Relaxed);
    outcome.result = sum.sum();
    outcome
}
