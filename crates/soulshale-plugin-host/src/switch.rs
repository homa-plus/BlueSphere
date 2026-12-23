//! Turning plugins off and on while the server runs (`soulshale plugins disable|enable`), for
//! the native plugins and the child plugins of a hosting layer.
//!
//! A native plugin that is turned off takes no new call from then on, except its `disable`.
//! Then everything it registered goes, and its id is refused. Calls that were running on other
//! threads end by themselves: the global owner looks for them once per tick and answers when
//! none is left ([`PluginHost::finish_switches`]); it never waits, as they may wait for it.
//!
//! Turned on, a plugin is a new one with an id of its own, in a private copy of the library:
//! the state a library keeps in its statics is set once (the SDK's too), so its `load` cannot
//! run twice in the same mapping. The library is the one found at the start, whatever happened
//! to its file since. The old mapping stays, as after a development reload. `load` runs on a
//! background thread, `enable` in the tick after it.
//!
//! What the server reads only at its start cannot be taken away or added later
//! ([`Inner::keeps_on`], [`Inner::only_at_start`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_abi::{Status, status};
use soulshale_platform::time::{Duration, Instant};

use crate::loader::{self, Manifest};
use crate::lockcheck::CheckedMutex;
use crate::{
    GlobalWorlds, Inner, LOADED, MANAGER_SERVICE, Plugin, PluginEntry, PluginHost, Sender, Service,
    canonical, context, crash, entry, manager_op, off, pins,
};

/// Name of the service a plugin that runs child plugins offers to turn them on and off
/// (version 1: [`crate::ManagerTable`] with [`manager_op::ENABLE`], which loads or resumes the
/// child, and [`manager_op::DISABLE`], which stops and removes it). The name of a request is
/// the child's id.
pub const CHILD_MANAGER_SERVICE: &str = "soulshale.child-manager";

/// Why a plugin that was turned off does not run.
pub(crate) const TURNED_OFF: &str =
    "it was turned off (/soulshale plugins enable turns it on again)";

/// How long the answer waits for the plugin's last calls to end.
const LAST_CALLS: Duration = Duration::from_secs(10);

/// How turning a plugin on or off ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Switched {
    /// It is off. `pack`: the data pack of its package is still on.
    Off {
        /// See above.
        pack: bool,
    },
    /// It is off, but calls into it still run on these threads. It can be turned on again once
    /// they ended.
    StillRuns(Vec<String>),
    /// It runs. `pack`: its package has a data pack, which loads at the next start.
    On {
        /// See above.
        pack: bool,
    },
    /// It runs from the next start on: it provides this, which is read only then.
    NextStart(String),
    /// It does not run, and why.
    Failed(String),
}

/// Gets the end of a [`PluginHost::turn_off`] or [`PluginHost::turn_on`], on the global owner.
pub type SwitchReply = Box<dyn FnOnce(Switched) + Send>;

/// What a plugin is, for who turns it on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// A native plugin.
    Native,
    /// A child plugin of a hosting layer (`hosting.add_child`).
    Child,
    /// A plugin its hosting plugin manages alone (`set_hosted_plugins`: the Java plugins).
    Hosted,
}

/// A plugin that can be turned on or off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// What it is.
    pub kind: TargetKind,
    /// `<kind>:<id>`: names it also when another kind has a plugin of the same name.
    pub key: String,
    /// Its id (the name of a [`TargetKind::Hosted`] one).
    pub id: String,
    /// Its name as `/plugins` shows it.
    pub name: String,
    /// Whether it runs.
    pub running: bool,
}

/// A plugin that asked for a service of another one.
pub(crate) struct ServiceUser {
    pub(crate) provider: u32,
    pub(crate) user: u32,
    name: String,
}

/// The native plugins that are being turned on or off.
#[derive(Default)]
pub(crate) struct Switches {
    /// Read once per tick.
    active: AtomicBool,
    list: CheckedMutex<Vec<Switch>>,
}

struct Switch {
    id: String,
    stage: Stage,
    reply: Option<SwitchReply>,
}

type Loaded = Arc<CheckedMutex<Option<Result<Arc<Plugin>, String>>>>;

enum Stage {
    /// Its last calls end; with `again` it starts anew after that.
    Stopping {
        plugin: Arc<Plugin>,
        since: Instant,
        again: Option<loader::Package>,
    },
    /// Its `load` runs on a background thread.
    Loading(loader::Package, Loaded),
}

impl Plugin {
    /// `<kind>:<id>`, as the list of the plugins that are off has it.
    pub(crate) fn key(&self) -> String {
        match (&self.parent, &self.group) {
            (None, _) => off::key(None, self.id()),
            (_, group) => off::key(Some(group.as_deref().unwrap_or("plugin")), self.id()),
        }
    }

    /// The plugin's `disable` on the global owner, also of a plugin that takes no calls.
    pub(crate) fn call_disable(&self, worlds: &mut dyn GlobalWorlds) {
        let mut ctx = context::CallCtx::lifecycle(worlds, self);
        self.call_always("disable", || {
            context::open_call(&mut ctx, |raw| {
                // SAFETY: validated entry; the context lives for the call.
                unsafe { (self.info.disable)(raw) }
            })
        });
    }
}

impl Inner {
    /// The plugin's `enable` on the global owner; tells the console and the other plugins when
    /// it succeeded.
    pub(crate) fn call_enable(&self, plugin: &Plugin, worlds: &mut dyn GlobalWorlds) -> Status {
        // On the heap: a plugin that keeps the pointer past `enable` never finds a later
        // callback's context (on the stack) at its address.
        let mut ctx = Box::new(context::CallCtx::lifecycle(worlds, plugin));
        let result = plugin.call("enable", || {
            context::open_call(&mut ctx, |raw| {
                // SAFETY: validated entry; the context lives for the call.
                unsafe { (plugin.info.enable)(raw) }
            })
        });
        drop(ctx);
        if result == status::OK {
            log::info!(
                "{} plugin {} {}",
                crate::console::success("Enabled"),
                crate::console::name(plugin.id()),
                plugin.manifest.version
            );
            self.plugin_state(plugin, true);
            self.tell_apis(plugin.local, true);
        }
        result
    }

    /// Lists a plugin that is not loaded, with the reason; replaces its earlier entry.
    pub(crate) fn list_off(&self, manifest: &Manifest, group: Option<&str>, reason: &str) {
        let mut failed = self.failed.write().unwrap_or_else(PoisonError::into_inner);
        failed.retain(|(id, e)| *id != manifest.id || e.group.as_deref() != group);
        failed.push((
            manifest.id.clone(),
            PluginEntry {
                group: group.map(str::to_owned),
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                description: manifest.description.clone(),
                authors: manifest.authors.clone(),
                website: manifest.website.clone(),
                enabled: false,
                reason: reason.to_owned(),
            },
        ));
    }

    pub(crate) fn unlist(&self, key: &str) {
        self.failed
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, e)| off::key(e.group.as_deref(), id) != key);
    }

    /// Whether [`Inner::list_off`] lists `key`.
    fn is_listed(&self, key: &str) -> bool {
        self.failed
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(id, e)| off::key(e.group.as_deref(), id) == key)
    }

    /// Notes that `user` got the table of `service`.
    pub(crate) fn uses_service(&self, user: &Plugin, service: &Service) {
        if user.local == service.plugin {
            return;
        }
        let mut users = self
            .service_users
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let known = users.iter().any(|u| {
            (u.provider, u.user) == (service.plugin, user.local) && u.name == service.name
        });
        if !known {
            users.push(ServiceUser {
                provider: service.plugin,
                user: user.local,
                name: service.name.clone(),
            });
        }
    }

    fn live(&self) -> Vec<Arc<Plugin>> {
        let mut plugins = self
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        plugins.retain(|p| !p.removed.load(Ordering::Acquire));
        plugins
    }

    pub(crate) fn native(&self, id: &str) -> Option<Arc<Plugin>> {
        self.live()
            .into_iter()
            .find(|p| p.parent.is_none() && p.id() == id)
    }

    /// Why a native plugin cannot be stopped while the server runs.
    fn keeps_on(&self, plugin: &Plugin) -> Option<String> {
        let local = plugin.local;
        self.runs_plugins(local)
            .or_else(|| self.read_at_start(local))
            .or_else(|| self.is_needed(plugin))
    }

    /// Plugins inside it: they would stop without a word, and a layer's runtime does not start
    /// twice in one process.
    fn runs_plugins(&self, local: u32) -> Option<String> {
        let manages = self
            .services
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|s| {
                s.plugin == local
                    && [MANAGER_SERVICE, CHILD_MANAGER_SERVICE].contains(&s.name.as_str())
            });
        let mut names: Vec<String> = self
            .live()
            .iter()
            .filter(|p| p.parent.as_ref().is_some_and(|q| q.local == local))
            .map(|p| p.manifest.name.clone())
            .collect();
        let hosted = self.hosted.read().unwrap_or_else(PoisonError::into_inner);
        for (_, entries) in hosted.iter().filter(|(host, _)| *host == local) {
            names.extend(entries.iter().map(|e| e.name.clone()));
        }
        drop(hosted);
        if names.is_empty() {
            return manages.then(|| "it runs the plugins of another kind".to_owned());
        }
        Some(format!(
            "it runs other plugins ({}); turn those off one by one",
            some_of(&names)
        ))
    }

    /// What the worlds and the player data are built on from the start.
    fn read_at_start(&self, local: u32) -> Option<String> {
        fn has<T>(list: &CheckedMutex<Vec<T>>, own: impl Fn(&T) -> bool) -> bool {
            let list = list.lock().unwrap_or_else(PoisonError::into_inner);
            list.iter().any(own)
        }
        let generator = self
            .generator
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(p, _)| *p == local);
        let terrain = generator
            || has(&self.named_generators, |(_, p, _)| *p == local)
            || has(&self.density_functions, |d| d.plugin == local)
            || has(&self.populators, |(p, _)| *p == local);
        let players = self
            .player_data
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(p, _)| *p == local);
        let what = if terrain {
            "it generates terrain, which worlds would miss"
        } else if players {
            "it stores the data of the players"
        } else if self.registry_modifiers.has_plugin(local) {
            "it changed the game's registries when the server started"
        } else {
            return None;
        };
        Some(format!(
            "{what}. To run without it, stop the server and take it out of the plugins folder"
        ))
    }

    /// Plugins that need it, or call it directly.
    fn is_needed(&self, plugin: &Plugin) -> Option<String> {
        let live = self.live();
        let running = |local: u32| {
            live.iter()
                .find(|p| p.local == local && p.enabled.load(Ordering::Acquire))
        };
        let needing: Vec<String> = live
            .iter()
            .filter(|p| p.enabled.load(Ordering::Acquire))
            .filter(|p| p.manifest.depends.iter().any(|d| d == plugin.id()))
            .map(|p| p.manifest.name.clone())
            .collect();
        if !needing.is_empty() {
            return Some(format!(
                "other plugins need it ({}); turn those off first",
                some_of(&needing)
            ));
        }
        let users = self
            .service_users
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        users
            .iter()
            .filter(|u| u.provider == plugin.local)
            .find_map(|u| Some((running(u.user)?.manifest.name.clone(), &u.name)))
            .map(|(user, service)| {
                format!("{user} uses its service {service}; turn {user} off first")
            })
    }

    /// The library of `package` for one more start: the file itself the first time this process
    /// loads it, else a private copy (removed at the next start).
    fn library_for_start(&self, package: &loader::Package) -> Result<PathBuf, String> {
        let library = canonical(&package.library);
        let bytes = soulshale_platform::fs::read(&library)
            .map_err(|e| format!("{}: {e}; restart the server", library.display()))?;
        if loader::sha256_bytes(&bytes) != package.sha256 {
            return Err(format!(
                "{} changed since the start; restart the server",
                library.display()
            ));
        }
        {
            let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
            if !loaded.contains(&library) {
                loaded.push(library.clone());
                return Ok(library);
            }
        }
        let copy = loader::private_dir(&self.dir, ".cache")?.join(format!(
            "{}-{}-{}-{}",
            package.manifest.id,
            soulshale_platform::process::id(),
            self.dev_copies.fetch_add(1, Ordering::Relaxed),
            loader::library_file(&package.manifest.library)
        ));
        soulshale_platform::fs::write(&copy, &bytes)
            .map_err(|e| format!("{}: {e}", copy.display()))?;
        Ok(copy)
    }

    fn switching(&self, id: &str) -> bool {
        self.switches
            .list
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|s| s.id == id)
    }

    fn add_switch(&self, switch: Switch) {
        self.switches
            .list
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(switch);
        self.switches.active.store(true, Ordering::Release);
    }
}

impl PluginHost {
    /// Reads the list of the plugins that are off and tells the console about them.
    pub(crate) fn read_off(&self, packages: &[loader::Package]) {
        if let Err(e) = self.inner.off.load() {
            log::error!(
                "Cannot read the list of the plugins that are turned off: {e}. Every plugin \
                 loads now, also those. Repair or delete the file"
            );
            return;
        }
        let native = |key: &str| {
            packages
                .iter()
                .any(|p| off::key(None, &p.manifest.id) == key)
        };
        let mut keys = self.inner.off.all();
        keys.retain(|key| !key.starts_with(off::NATIVE) || native(key));
        if !keys.is_empty() {
            log::warn!(
                "Turned off with /soulshale plugins disable: {}. /soulshale plugins enable \
                 <plugin> turns one on again",
                keys.join(", ")
            );
        }
    }

    pub(crate) fn keep_package(&self, package: &loader::Package) {
        self.inner
            .packages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(package.manifest.id.clone(), package.clone());
    }

    fn package(&self, id: &str) -> Option<loader::Package> {
        let packages = self.inner.packages.lock();
        let packages = packages.unwrap_or_else(PoisonError::into_inner);
        packages.get(id).cloned()
    }

    /// Whether the data pack of the package `id` is one of the server's.
    fn has_loaded_pack(&self, id: &str) -> bool {
        self.data_packs().iter().any(|(pack, _)| pack == id)
    }

    /// Every plugin there is, whether it runs or not.
    pub fn targets(&self) -> Vec<Target> {
        let mut out: Vec<Target> = self
            .inner
            .live()
            .iter()
            .map(|p| Target {
                kind: if p.parent.is_some() {
                    TargetKind::Child
                } else {
                    TargetKind::Native
                },
                key: p.key(),
                id: p.id().to_owned(),
                name: p.manifest.name.clone(),
                running: p.runs(),
            })
            .collect();
        let failed = self.inner.failed.read();
        for (id, e) in failed.unwrap_or_else(PoisonError::into_inner).iter() {
            let key = off::key(e.group.as_deref(), id);
            if !out.iter().any(|t| t.key == key) {
                out.push(Target {
                    kind: if e.group.is_some() {
                        TargetKind::Child
                    } else {
                        TargetKind::Native
                    },
                    key,
                    id: id.clone(),
                    name: e.name.clone(),
                    running: false,
                });
            }
        }
        let hosted = self.inner.hosted.read();
        for (_, entries) in hosted.unwrap_or_else(PoisonError::into_inner).iter() {
            out.extend(entries.iter().map(|e| Target {
                kind: TargetKind::Hosted,
                key: format!("java:{}", e.name),
                id: e.name.clone(),
                name: e.name.clone(),
                running: e.enabled,
            }));
        }
        out
    }

    /// The plugins `name` means: a [`Target::key`], an id or a name, whatever the case. Several
    /// when plugins of different kinds have the name.
    pub fn find_targets(&self, name: &str) -> Vec<Target> {
        let mut all = self.targets();
        let is = |s: &str| s.eq_ignore_ascii_case(name);
        if let Some(exact) = all.iter().position(|t| is(&t.key)) {
            return vec![all.swap_remove(exact)];
        }
        all.retain(|t| is(&t.id) || is(&t.name));
        if all.is_empty() {
            // Its layer did not come to list it (its file is broken or gone).
            let off = self.inner.off.all();
            all.extend(off.into_iter().filter(|key| is(key)).filter_map(|key| {
                let (kind, id) = key.split_once(':')?;
                (kind != off::NATIVE).then(|| Target {
                    kind: TargetKind::Child,
                    id: id.to_owned(),
                    name: id.to_owned(),
                    running: false,
                    key: key.clone(),
                })
            }));
        }
        all
    }

    /// Whether the server requires the plugin (`plugins.required`).
    pub fn is_required(&self, target: &Target) -> bool {
        self.inner.required.names().iter().any(|name| {
            name.eq_ignore_ascii_case(&target.id) || name.eq_ignore_ascii_case(&target.name)
        })
    }

    /// Why the native plugin `id` cannot be turned off while the server runs.
    pub fn stays_on(&self, id: &str) -> Option<String> {
        self.inner.keeps_on(&*self.inner.native(id)?)
    }

    /// Turns the native plugin `id` off, also for the next starts: its `disable` runs now, on
    /// the global owner, and `reply` gets the end. `Ok` with a text when the list of the
    /// plugins that are off could not be written: it comes back at the next start then.
    ///
    /// # Errors
    /// When there is no such plugin, it is off already or it cannot be stopped; nothing
    /// changed then.
    pub fn turn_off(
        &self,
        id: &str,
        worlds: &mut dyn GlobalWorlds,
        reply: SwitchReply,
    ) -> Result<Option<String>, String> {
        let inner = &self.inner;
        if inner.switching(id) {
            return Err(BUSY.to_owned());
        }
        let key = off::key(None, id);
        let pack = self.has_loaded_pack(id);
        let Some(plugin) = inner.native(id) else {
            if !inner.is_listed(&key) {
                return Err("there is no such plugin".to_owned());
            }
            if inner.off.contains(&key) {
                return Err("it is off already".to_owned());
            }
            let unsaved = inner.off.set(&key, true).err();
            if let Some(package) = self.package(id) {
                inner.list_off(&package.manifest, None, TURNED_OFF);
            }
            reply(Switched::Off { pack });
            return Ok(unsaved);
        };
        if let Some(why) = inner.keeps_on(&plugin) {
            return Err(why);
        }
        let unsaved = inner.off.set(&key, true).err();
        inner.add_switch(Switch {
            id: id.to_owned(),
            stage: Stage::Stopping {
                plugin: Arc::clone(&plugin),
                since: soulshale_platform::time::now(),
                again: None,
            },
            reply: Some(reply),
        });
        log::info!("Disabling plugin {id}");
        if plugin.enabled.load(Ordering::Acquire) {
            worlds.lend();
            inner.plugin_state(&plugin, false);
            plugin.set_stopped(Some(TURNED_OFF.to_owned()));
            plugin.enabled.store(false, Ordering::SeqCst);
            plugin.call_disable(worlds);
        }
        plugin.set_stopped(Some(TURNED_OFF.to_owned()));
        inner.unload(&plugin);
        inner.list_off(&plugin.manifest, None, TURNED_OFF);
        Ok(unsaved)
    }

    /// Turns the native plugin `id` on, also for the next starts: one that was turned off, did
    /// not load or crashed. It loads in the background; `reply` gets the end. `Ok` with a text
    /// as in [`Self::turn_off`]: it stays off at the next start then.
    ///
    /// # Errors
    /// When there is no such plugin, it runs already or it cannot start; nothing changed then.
    pub fn turn_on(&self, id: &str, reply: SwitchReply) -> Result<Option<String>, String> {
        let inner = &self.inner;
        if inner.switching(id) {
            return Err(BUSY.to_owned());
        }
        let old = inner.native(id);
        if old.as_ref().is_some_and(|p| p.runs()) {
            return Err("it runs already".to_owned());
        }
        let package = self
            .package(id)
            .ok_or("it was not in the plugins folder at the start; restart the server")?;
        if let Some(plugin) = &old
            && let Some(why) = inner
                .runs_plugins(plugin.local)
                .or_else(|| inner.read_at_start(plugin.local))
        {
            return Err(format!("{why}. Restart the server to start it again"));
        }
        let missing = package.manifest.depends.iter().find(|d| !self.is_loaded(d));
        if let Some(missing) = missing {
            return Err(format!("it needs {missing}, which does not run"));
        }
        let pins = pins::parse(&inner.settings.pins);
        if let Some(refused) = pins::refusal(&pins, id, &package.sha256) {
            return Err(refused);
        }
        let key = off::key(None, id);
        let unsaved = inner.off.set(&key, false).err();
        inner.unlist(&key);
        let stage = match old {
            Some(plugin) => {
                inner.unload(&plugin);
                Stage::Stopping {
                    plugin,
                    since: soulshale_platform::time::now(),
                    again: Some(package),
                }
            }
            None => self.start_loading(package),
        };
        inner.add_switch(Switch {
            id: id.to_owned(),
            stage,
            reply: Some(reply),
        });
        Ok(unsaved)
    }

    /// Loads `package` on a background thread.
    fn start_loading(&self, package: loader::Package) -> Stage {
        let loaded: Loaded = Arc::new(CheckedMutex::new("host.switch_loaded", None));
        let (host, to, from) = (self.clone(), Arc::clone(&loaded), package.clone());
        let job = move || {
            let result = host.inner.library_for_start(&from).and_then(|library| {
                host.start_package(&from, |data_version| {
                    entry::open(&library, &from.manifest, data_version)
                })
            });
            *to.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
        };
        match self.inner.server() {
            Some(server) => server.spawn_background(Box::new(job)),
            None => job(),
        }
        Stage::Loading(package, loaded)
    }

    /// Goes on with the plugins that are being turned on or off. Call once per tick from the
    /// global phase; one atomic load while there are none.
    pub fn finish_switches(&self, worlds: &mut dyn GlobalWorlds) {
        let switches = &self.inner.switches;
        if !switches.active.load(Ordering::Acquire) {
            return;
        }
        // The list keeps an entry while the plugin runs below: it is busy until the end.
        let ids: Vec<String> = switches
            .list
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|s| s.id.clone())
            .collect();
        for id in ids {
            self.finish_switch(&id, worlds);
        }
        let list = switches.list.lock().unwrap_or_else(PoisonError::into_inner);
        switches.active.store(!list.is_empty(), Ordering::Release);
    }

    fn finish_switch(&self, id: &str, worlds: &mut dyn GlobalWorlds) {
        /// What a look at a switch found, for after its lock.
        enum Next {
            Left(Arc<Plugin>, Option<loader::Package>),
            Loaded(Result<Arc<Plugin>, String>, loader::Package),
        }
        let next = {
            let list = self.inner.switches.list.lock();
            let mut list = list.unwrap_or_else(PoisonError::into_inner);
            let Some(switch) = list.iter_mut().find(|s| s.id == id) else {
                return;
            };
            match &mut switch.stage {
                Stage::Stopping {
                    plugin,
                    since,
                    again,
                } => {
                    let inside = crash::threads_in(plugin.tag);
                    if inside.is_empty() {
                        Next::Left(Arc::clone(plugin), again.take())
                    } else {
                        let late = again.is_none() && since.elapsed() >= LAST_CALLS;
                        let reply = switch.reply.take_if(|_| late);
                        drop(list);
                        if let Some(reply) = reply {
                            reply(Switched::StillRuns(inside));
                        }
                        return;
                    }
                }
                Stage::Loading(package, loaded) => {
                    let result = loaded.lock().unwrap_or_else(PoisonError::into_inner).take();
                    match result {
                        Some(result) => Next::Loaded(result, package.clone()),
                        None => return,
                    }
                }
            }
        };
        let end = match next {
            Next::Left(plugin, again) => {
                // What its last calls still registered.
                self.inner.forget(plugin.local);
                self.inner.commands.drop_plugin(plugin.local);
                if let Some(package) = again {
                    let stage = self.start_loading(package);
                    let list = self.inner.switches.list.lock();
                    let mut list = list.unwrap_or_else(PoisonError::into_inner);
                    if let Some(switch) = list.iter_mut().find(|s| s.id == id) {
                        switch.stage = stage;
                    }
                    return;
                }
                Switched::Off {
                    pack: self.has_loaded_pack(id),
                }
            }
            Next::Loaded(loaded, package) => self.finish_start(loaded, &package, worlds),
        };
        let reply = {
            let list = self.inner.switches.list.lock();
            let mut list = list.unwrap_or_else(PoisonError::into_inner);
            let at = list.iter().position(|s| s.id == id);
            at.and_then(|at| list.swap_remove(at).reply)
        };
        if let Some(reply) = reply {
            reply(end);
        }
    }

    /// Enables a plugin whose `load` returned.
    fn finish_start(
        &self,
        loaded: Result<Arc<Plugin>, String>,
        package: &loader::Package,
        worlds: &mut dyn GlobalWorlds,
    ) -> Switched {
        let inner = &self.inner;
        let id = &package.manifest.id;
        let (why, end) = match loaded {
            Err(why) => (why.clone(), Switched::Failed(why)),
            Ok(plugin) => {
                if let Some(what) = plugin.needs_start.get() {
                    (
                        "it starts with the next start of the server".to_owned(),
                        Switched::NextStart(what.clone()),
                    )
                } else {
                    plugin.loading.store(false, Ordering::Release);
                    plugin.set_stopped(None);
                    plugin.enabled.store(true, Ordering::SeqCst);
                    worlds.lend();
                    let enabled = inner.call_enable(&plugin, worlds);
                    if enabled == status::OK {
                        inner.commands.request_rebuild();
                        return Switched::On {
                            pack: !self.has_loaded_pack(id) && loader::has_data_pack(&package.path),
                        };
                    }
                    let why = format!("its enable failed (status {enabled})");
                    (why.clone(), Switched::Failed(why))
                }
            }
        };
        if let Switched::Failed(why) = &end {
            log::error!("Turning plugin {id} on failed: {why}; it does not run");
        }
        // Also one whose `load` failed: it is in the list of the plugins with its reason there.
        if let Some(plugin) = inner.native(id) {
            plugin.stop(why.clone());
            inner.unload(&plugin);
        }
        inner.list_off(&package.manifest, None, &why);
        end
    }

    /// Turns the child plugin `target` on or off, also for the next starts, through the plugin
    /// that runs it, which answers `sender`. `Ok` with a text as in [`Self::turn_off`].
    ///
    /// # Errors
    /// When it runs (or is off) already or its hosting plugin cannot do it; nothing changed
    /// then.
    pub fn switch_child(
        &self,
        target: &Target,
        on: bool,
        sender: &Sender,
    ) -> Result<Option<String>, String> {
        let inner = &self.inner;
        let (id, key) = (target.id.as_str(), target.key.as_str());
        let child = inner
            .live()
            .into_iter()
            .find(|p| p.parent.is_some() && p.key() == key);
        if on && child.as_ref().is_some_and(|c| c.runs()) {
            return Err("it runs already".to_owned());
        }
        if !on && child.is_none() && inner.off.contains(key) {
            return Err("it is off already".to_owned());
        }
        let host = child
            .as_ref()
            .and_then(|c| c.parent.as_ref())
            .map(|p| p.local);
        let manager = self
            .manager_named(CHILD_MANAGER_SERVICE, host)
            .ok_or("the layer that runs it is not running, or too old for this: update it")?;
        let was_off = inner.off.contains(key);
        let unsaved = inner.off.set(key, !on).err();
        let op = if on {
            manager_op::ENABLE
        } else {
            manager_op::DISABLE
        };
        if let Err(e) = self.ask_manager(manager, op, id, sender) {
            let _ = inner.off.set(key, was_off);
            return Err(e);
        }
        if on {
            inner.unlist(key);
        } else if child.is_none() {
            // One that crashed before is listed with another reason.
            let mut failed = inner.failed.write().unwrap_or_else(PoisonError::into_inner);
            for (id, e) in failed.iter_mut() {
                if off::key(e.group.as_deref(), id) == key {
                    TURNED_OFF.clone_into(&mut e.reason);
                }
            }
        }
        Ok(unsaved)
    }
}

const BUSY: &str = "it is being turned on or off right now";

/// Up to three names, then how many more.
fn some_of(names: &[String]) -> String {
    let shown = names.iter().take(3).map(String::as_str);
    let shown = shown.collect::<Vec<_>>().join(", ");
    match names.len().checked_sub(3) {
        None | Some(0) => shown,
        Some(more) => format!("{shown} and {more} more"),
    }
}
