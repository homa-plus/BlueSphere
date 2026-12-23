//! `soulshale plugins enable|disable <plugin>` for plugins of every kind: the name says
//! which. The plugin host turns native plugins on and off itself
//! ([`soulshale_plugin_host::PluginHost::turn_on`]); the layer that runs a WebAssembly or Java
//! plugin does it for those and answers the sender.

use soulshale_command::error::CommandError;
use soulshale_plugin_host::{Switched, Target, TargetKind, manager_op};
use soulshale_protocol::text::{Arg, Component, style};

use super::plugin_manager::{err, manage, started, t, value};
use super::source::CommandSource;
use crate::global::Global;
use crate::server::Server;

/// Turns the plugin `name` on or off.
pub(super) fn run(
    on: bool,
    name: &str,
    source: &CommandSource,
    frame: &crate::frame::Frame,
) -> Result<i32, CommandError> {
    if source.sandboxed {
        return Err(err(
            "sandboxed",
            "A WebAssembly plugin cannot turn plugins on or off",
            vec![],
        ));
    }
    let global = &*frame.global;
    let plugins = &global.plugin.plugins;
    let code = if on {
        manager_op::ENABLE
    } else {
        manager_op::DISABLE
    };
    let mut found = plugins.find_targets(name);
    if found.len() > 1 {
        return Err(err(
            "ambiguous",
            "Several plugins are called %s. Say which one: %s",
            vec![value(name), value(keys(&found))],
        ));
    }
    let Some(target) = found.pop() else {
        // A Java plugin that is not loaded: its layer finds the file.
        if plugins.plugin_manager().is_some() {
            return manage(code, name.to_owned(), source, frame);
        }
        return Err(err(
            "unknown",
            "There is no plugin %s; /soulshale plugins lists them",
            vec![value(name)],
        ));
    };
    let warning = (!on && plugins.is_required(&target)).then(|| {
        style::warning(t(
            "required",
            "%s is a required plugin (plugins.required): only operators can join until it runs again",
            vec![value(target.name.clone())],
        ))
    });
    if target.kind == TargetKind::Hosted {
        let done = manage(code, target.id, source, frame)?;
        if let Some(warning) = warning {
            source.send_system(&global.parts(), warning);
        }
        return Ok(done);
    }
    if !on
        && target.kind == TargetKind::Native
        && let Some(why) = plugins.stays_on(&target.id)
    {
        return Err(refused(on, &target, why));
    }
    let handle = frame
        .handle
        .get()
        .ok_or_else(|| err("not_running", "The server is not running", vec![]))?;
    source.send_system(&global.parts(), started(code, &target.name));
    let source = source.clone();
    handle.run_global(move |server: &mut Server| {
        let plugins = server.global().plugin.plugins.clone();
        let result = if target.kind == TargetKind::Child {
            plugins.switch_child(&target, on, &source.plugin_sender())
        } else {
            let (to, name) = (source.clone(), target.name.clone());
            let reply = Box::new(move |end| {
                for line in ended(&name, end) {
                    to.send_system(&to.global(), line);
                }
            });
            if on {
                plugins.turn_on(&target.id, reply)
            } else {
                server.turn_plugin_off(&target.id, reply)
            }
        };
        match result {
            Ok(unsaved) => {
                for line in unsaved.map(|e| not_saved(on, e)).into_iter().chain(warning) {
                    source.send_system(&source.global(), line);
                }
            }
            Err(why) => source.send_failure(&source.global(), refusal(on, &target, why)),
        }
    });
    Ok(1)
}

fn refusal(on: bool, target: &Target, why: String) -> Component {
    let (key, fallback) = if on {
        ("cannot_enable", "%s cannot be enabled: %s")
    } else {
        ("cannot_disable", "%s cannot be disabled: %s")
    };
    t(
        key,
        fallback,
        vec![value(target.name.clone()), Arg::String(why)],
    )
}

fn refused(on: bool, target: &Target, why: String) -> CommandError {
    err(
        "refused",
        "%s",
        vec![Arg::Component(Box::new(refusal(on, target, why)))],
    )
}

/// The change holds only until the next start.
fn not_saved(on: bool, e: String) -> Component {
    let (key, fallback) = if on {
        (
            "not_saved.on",
            "The list of disabled plugins could not be changed, so it is off again after a restart: %s",
        )
    } else {
        (
            "not_saved.off",
            "The list of disabled plugins could not be changed, so it is on again after a restart: %s",
        )
    };
    style::warning(t(key, fallback, vec![Arg::String(e)]))
}

/// The answers when a native plugin was turned on or off.
fn ended(name: &str, end: Switched) -> Vec<Component> {
    let name = || value(name);
    match end {
        Switched::Off { pack } => {
            let mut lines = vec![style::success(t(
                "off",
                "%s is disabled. It stays off, also after a restart, until you enable it",
                vec![name()],
            ))];
            if pack {
                lines.push(style::text(t(
                    "off.pack",
                    "Its data pack is still on; /datapack disable turns it off",
                    vec![],
                )));
            }
            lines
        }
        Switched::StillRuns(threads) => vec![style::warning(t(
            "still_runs",
            "%s is disabled, but some of its work has not ended yet (%s). You can enable it once that is done",
            vec![name(), Arg::String(threads.join(", "))],
        ))],
        Switched::On { pack } => {
            let mut lines = vec![style::success(t("on", "%s is enabled", vec![name()]))];
            if pack {
                lines.push(style::text(t(
                    "on.pack",
                    "Its data pack loads when the server starts next",
                    vec![],
                )));
            }
            lines
        }
        Switched::NextStart(what) => vec![style::warning(t(
            "next_start",
            "%s starts when the server starts next: it brings a %s, which is only read then",
            vec![name(), Arg::String(what)],
        ))],
        Switched::Failed(why) => vec![style::error(t(
            "failed",
            "%s did not start: %s",
            vec![name(), Arg::String(why)],
        ))],
    }
}

fn keys(targets: &[Target]) -> String {
    let keys: Vec<&str> = targets.iter().map(|t| t.key.as_str()).collect();
    keys.join(", ")
}

/// The names for the tab completion: the plugins that can be turned on (`off`) or off.
pub(crate) fn names(global: &Global, off: bool) -> Vec<String> {
    let plugins = &global.plugin.plugins;
    let all = plugins.targets();
    let mut names: Vec<String> = all
        .iter()
        .filter(|t| t.running != off)
        .filter(|t| off || t.kind != TargetKind::Native || plugins.stays_on(&t.id).is_none())
        .map(|t| {
            let same = |o: &&Target| {
                o.name.eq_ignore_ascii_case(&t.name) || o.id.eq_ignore_ascii_case(&t.name)
            };
            if all.iter().filter(same).count() > 1 {
                t.key.clone()
            } else {
                t.name.clone()
            }
        })
        .collect();
    names.sort();
    names
}
