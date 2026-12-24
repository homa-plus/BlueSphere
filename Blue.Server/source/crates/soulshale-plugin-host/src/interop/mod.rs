//! Calls between plugins of every kind (`soulshale.interop`): the directory of the APIs they
//! offer, who offers and who calls, and what a sandboxed caller may call. The calls themselves
//! are in [`call`] (at once, on the caller's thread) and [`later`] (as a task of the provider).
//!
//! State owner: the host. The directory, the identities of hosted plugins and the rights of
//! children are immutable snapshots replaced under a lock of their own, so a call takes no lock
//! of the host. A plugin holds only numbers, never a pointer of another plugin: a provider can
//! go away at any time, and its API lives as long as a call runs in it.

mod call;
mod later;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};

use arc_swap::ArcSwap;
use soulshale_abi::events::{self as ev, event};
use soulshale_abi::hosting::{ChildRights, hosting_limits};
use soulshale_abi::interop::{
    ApiInfo, ApiSpec, FunctionFn, FunctionInfo, FunctionSpec, function_access, function_flag,
    interop_limits, plugin_kind,
};
use soulshale_abi::{self as abi, status};

use crate::api::events::convert::Conv;
use crate::api::generate::str_arg;
use crate::api::{Error, Result};
use crate::events::bus::{self, record};
use crate::lockcheck::CheckedMutex;
use crate::user::UserData;
use crate::{Inner, Plugin, loader};

/// The right that lets a sandboxed plugin call every function of a plugin, before its id.
const CALL_RIGHT: &str = "plugins.call.";
/// The longest part of an API's name after the plugin's id, and the longest function name.
const MAX_NAME: usize = 64;
/// The longest name of a right.
const MAX_RIGHT: usize = 128;
/// The bits of a function's number that hold its index in its API.
const INDEX_BITS: u32 = 16;

/// A plugin a plugin hosts itself, as the other plugins know it (`hosting.open_identity`).
#[derive(Debug)]
pub(crate) struct Identity {
    /// The local index of the hosting plugin.
    host: u32,
    id: String,
    closed: AtomicBool,
}

/// Who offers or calls: a plugin, or one it hosts.
#[derive(Clone)]
pub(crate) struct Who {
    plugin: Arc<Plugin>,
    hosted: Option<Arc<Identity>>,
}

impl Who {
    pub(crate) fn id(&self) -> &str {
        self.hosted.as_ref().map_or(self.plugin.id(), |h| &h.id)
    }

    fn kind(&self) -> u32 {
        if self.hosted.is_some() {
            plugin_kind::HOSTED
        } else if self.sandboxed() {
            plugin_kind::SANDBOXED
        } else {
            plugin_kind::NATIVE
        }
    }

    fn sandboxed(&self) -> bool {
        self.plugin.parent.is_some()
    }

    fn is(&self, other: &Who) -> bool {
        let same = match (&self.hosted, &other.hosted) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        same && Arc::ptr_eq(&self.plugin, &other.plugin)
    }

    /// Whether it runs: its functions can be called, and it takes replies.
    fn runs(&self) -> bool {
        self.plugin.takes_calls()
            && !self.plugin.loading.load(Ordering::Acquire)
            && self
                .hosted
                .as_ref()
                .is_none_or(|h| !h.closed.load(Ordering::Acquire))
    }
}

struct Function {
    name: String,
    open: bool,
    flags: u32,
}

/// An offered API.
struct Api {
    /// Never used again; [`Interop::resolve`].
    number: u64,
    name: String,
    major: u32,
    minor: u32,
    /// The owner whose tasks run its functions for `call_later`.
    later: u32,
    functions: Vec<Function>,
    run: FunctionFn,
    /// Before `provider`: freed through its plugin.
    user: UserData,
    provider: Who,
    /// The others were told that it is there.
    told: AtomicBool,
}

/// A function of an API.
#[derive(Clone)]
struct Target {
    api: Arc<Api>,
    index: u32,
}

impl Target {
    fn function(&self) -> &Function {
        &self.api.functions[self.index as usize]
    }

    /// `shop:orders.price`.
    fn name(&self) -> String {
        format!("{}.{}", self.api.name, self.function().name)
    }
}

/// The published APIs.
#[derive(Clone, Default)]
struct Directory {
    /// By name, one per major version.
    names: HashMap<String, Vec<Arc<Api>>>,
    numbers: HashMap<u64, Arc<Api>>,
}

/// What a child plugin may do (`hosting.set_child_rights`).
#[derive(Default)]
struct Rights {
    all: HashSet<String>,
    /// The plugins it may call, out of `all`.
    calls: HashSet<String>,
    /// The command that gives it a right.
    grant: String,
}

type Snapshot<T> = ArcSwap<T>;

#[derive(Default)]
pub(crate) struct Interop {
    directory: Snapshot<Directory>,
    identities: Snapshot<HashMap<u32, Arc<Identity>>>,
    /// By the child's local index.
    rights: Snapshot<HashMap<u32, Arc<Rights>>>,
    /// Held while one of the snapshots is replaced; the last number of an API and an identity.
    writer: CheckedMutex<(u64, u32)>,
    /// Refused callers the console was told of: the caller's local index and the provider's id.
    refused: CheckedMutex<HashSet<(u32, String)>>,
    later: later::Later,
}

/// Refuses more bytes than a request, an answer or an event may have.
pub(crate) fn check_size(len: usize) -> Result<()> {
    if len > interop_limits::MAX_DATA as usize {
        return Err(Error::new(
            status::LIMIT,
            format!("{len} bytes are too many: at most 1 MiB"),
        ));
    }
    Ok(())
}

fn valid_name(name: &str, allowed: impl Fn(u8) -> bool) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| allowed(b) || matches!(b, b'_' | b'-' | b'.'))
}

/// The id of a hosted plugin for its name.
fn hosted_id(name: &str) -> String {
    name.chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '_' | '-') => c,
            _ => '_',
        })
        .collect()
}

/// The functions of a spec, whose records lie `size` bytes apart.
///
/// # Safety
/// The records and their names are valid for the call.
unsafe fn functions(items: abi::Items<FunctionSpec>) -> Result<Vec<Function>> {
    if items.len == 0 || items.len > interop_limits::MAX_FUNCTIONS as usize {
        return Err(Error::new(status::LIMIT, "an API has 1 to 256 functions"));
    }
    if items.ptr.is_null() {
        return Err(Error::invalid("the functions are null"));
    }
    // SAFETY: there is at least one record; every version of it begins with its size.
    let step = unsafe { items.ptr.cast::<u32>().read() } as usize;
    if step < size_of::<FunctionSpec>() || !step.is_multiple_of(align_of::<FunctionSpec>()) {
        return Err(Error::invalid("a function record is too small"));
    }
    let mut out: Vec<Function> = Vec::with_capacity(items.len);
    for i in 0..items.len {
        // SAFETY: the caller's array has `len` records of `step` bytes.
        let spec = unsafe { items.ptr.byte_add(i * step).read() };
        if spec.size as usize != step {
            return Err(Error::invalid("the function records differ in size"));
        }
        // SAFETY: guaranteed by the caller.
        let name = unsafe { str_arg(spec.name) }?;
        if !valid_name(name, |b| b.is_ascii_alphanumeric()) {
            return Err(Error::invalid(format!(
                "{name:?} is no function name: 1 to 64 letters, digits, _, - and ."
            )));
        }
        if out.iter().any(|f| f.name == name) {
            return Err(Error::invalid(format!("two functions are named {name}")));
        }
        if spec.flags & !(function_flag::NESTED | function_flag::CONCURRENT) != 0 {
            return Err(Error::invalid("unknown function flags"));
        }
        out.push(Function {
            name: name.to_owned(),
            open: spec.access == function_access::OPEN,
            flags: spec.flags,
        });
    }
    Ok(out)
}

impl Interop {
    /// `plugin`, or the plugin it hosts under `identity`.
    pub(crate) fn who(&self, plugin: &Arc<Plugin>, identity: u32) -> Result<Who> {
        let hosted = if identity == 0 {
            None
        } else {
            let identities = self.identities.load();
            let found = identities
                .get(&identity)
                .filter(|i| i.host == plugin.local)
                .ok_or_else(|| Error::not_found("no identity of this plugin with that number"))?;
            Some(Arc::clone(found))
        };
        Ok(Who {
            plugin: Arc::clone(plugin),
            hosted,
        })
    }

    /// The function with this number.
    fn resolve(&self, number: u64) -> Result<Target> {
        let directory = self.directory.load();
        let index = (number & ((1 << INDEX_BITS) - 1)) as u32;
        directory
            .numbers
            .get(&(number >> INDEX_BITS))
            .filter(|api| (index as usize) < api.functions.len())
            .map(|api| Target {
                api: Arc::clone(api),
                index,
            })
            .ok_or_else(|| Error::not_found("the API is gone or was offered anew; find it again"))
    }

    /// `interop.find`.
    pub(crate) fn find(&self, name: &str, major: u32, minor: u32, function: &str) -> Result<u64> {
        let directory = self.directory.load();
        let versions = directory
            .names
            .get(name)
            .ok_or_else(|| Error::not_found(format!("no plugin offers the API {name}")))?;
        let api = versions.iter().find(|a| a.major == major).ok_or_else(|| {
            let there: Vec<String> = versions
                .iter()
                .map(|a| format!("{}.{}", a.major, a.minor))
                .collect();
            Error::not_found(format!(
                "the API {name} is there as {}, not as {major}.x",
                there.join(" and ")
            ))
        })?;
        if api.minor < minor {
            return Err(Error::not_found(format!(
                "the API {name} is there as {major}.{}, which is older than {major}.{minor}",
                api.minor
            )));
        }
        let index = api
            .functions
            .iter()
            .position(|f| f.name == function)
            .ok_or_else(|| {
                Error::not_found(format!(
                    "the API {name} {major}.{} has no function {function}",
                    api.minor
                ))
            })?;
        if !api.provider.runs() {
            return Err(stopped(api));
        }
        Ok((api.number << INDEX_BITS) | index as u64)
    }

    /// `interop.apis`.
    pub(crate) fn list(&self, out: &mut dyn FnMut(&ApiInfo)) {
        let directory = self.directory.load_full();
        let mut apis: Vec<&Arc<Api>> = directory
            .numbers
            .values()
            .filter(|a| a.provider.runs())
            .collect();
        apis.sort_unstable_by_key(|a| (&a.name, a.major));
        for api in apis {
            let functions: Vec<FunctionInfo> = api
                .functions
                .iter()
                .map(|f| FunctionInfo {
                    size: abi::size_of::<FunctionInfo>(),
                    access: if f.open {
                        function_access::OPEN
                    } else {
                        function_access::RESTRICTED
                    },
                    flags: f.flags,
                    name: abi::Str::new(&f.name),
                })
                .collect();
            out(&ApiInfo {
                size: abi::size_of::<ApiInfo>(),
                kind: api.provider.kind(),
                major: api.major,
                minor: api.minor,
                name: abi::Str::new(&api.name),
                plugin: abi::Str::new(api.provider.id()),
                functions: abi::Items::new(&functions),
            });
        }
    }

    /// Whether `caller` may call `target`: a sandboxed plugin only what gives it no power it
    /// lacks. A right to call a plugin is a dangerous right itself, so this holds over several
    /// stations too.
    fn check_access(&self, caller: &Who, target: &Target) -> Result<()> {
        let provider = &target.api.provider;
        let open = target.function().open;
        if !caller.sandboxed() || caller.is(provider) || (open && !provider.sandboxed()) {
            return Ok(());
        }
        let rights = self.rights.load();
        let mine = rights.get(&caller.plugin.local);
        if mine.is_some_and(|r| r.calls.contains(provider.id())) {
            return Ok(());
        }
        let theirs = rights.get(&provider.plugin.local);
        let has = |right: &String| mine.is_some_and(|r| r.all.contains(right));
        let why = match theirs {
            _ if !open => "the function is restricted".to_owned(),
            None => format!("the rights of {} are not known", provider.id()),
            Some(theirs) => {
                let mut more: Vec<&str> = theirs
                    .all
                    .iter()
                    .filter(|r| !has(r))
                    .map(String::as_str)
                    .collect();
                if more.is_empty() {
                    return Ok(());
                }
                more.sort_unstable();
                format!(
                    "{} has rights {} does not have ({})",
                    provider.id(),
                    caller.id(),
                    more.join(", ")
                )
            }
        };
        let right = format!("{CALL_RIGHT}{}", provider.id());
        let allow = match mine.map(|r| r.grant.as_str()).filter(|g| !g.is_empty()) {
            Some(grant) => format!("{grant} {} {right}", caller.id()),
            None => format!("the right {right}"),
        };
        let text = format!(
            "{} may not call {} of {}: {why}. To allow it: {allow}",
            caller.id(),
            target.name(),
            provider.id()
        );
        let first = self
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((caller.plugin.local, provider.id().to_owned()));
        if first {
            log::warn!("{text}");
        }
        Err(Error::new(status::DENIED, text))
    }
}

/// The refusal of a call to a provider that does not run.
fn stopped(api: &Api) -> Error {
    Error::new(
        status::DISABLED,
        format!("the plugin {} does not run", api.provider.id()),
    )
}

impl Inner {
    /// `interop.offer`.
    pub(crate) fn offer_api(&self, plugin: &Arc<Plugin>, spec: &ApiSpec) -> Result<u64> {
        let running = self.is_running() && plugin.enabled.load(Ordering::Acquire);
        if !self.may_register(plugin) && !running {
            return Err(Error::new(
                status::WRONG_PHASE,
                "APIs are offered in load or while the plugin is enabled",
            ));
        }
        if (spec.size as usize) < size_of::<ApiSpec>() {
            return Err(Error::invalid("the API record is too small"));
        }
        let provider = self.interop.who(plugin, spec.identity)?;
        // SAFETY: the record and what it names are valid for the call.
        let name = unsafe { str_arg(spec.name) }?;
        let own = name.strip_prefix(provider.id()).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix(':').is_some_and(|rest| {
                    valid_name(rest, |b| b.is_ascii_lowercase() || b.is_ascii_digit())
                })
        });
        if !own {
            return Err(Error::invalid(format!(
                "{name:?} cannot be an API of {id}: its name is {id} or {id}:<name>",
                id = provider.id()
            )));
        }
        if ![
            abi::owner::GLOBAL,
            abi::owner::EXCLUSIVE,
            abi::owner::BACKGROUND,
        ]
        .contains(&spec.later)
        {
            return Err(Error::invalid(
                "later calls run on the global, exclusive or background owner",
            ));
        }
        // SAFETY: as above.
        let functions = unsafe { functions(spec.functions) }?;
        let (api, old) = {
            let mut writer = self.interop.lock();
            if provider
                .hosted
                .as_ref()
                .is_some_and(|h| h.closed.load(Ordering::Acquire))
            {
                return Err(Error::not_found("the identity was closed"));
            }
            let mut directory = Directory::clone(&self.interop.directory.load());
            let old = directory.take(|a| a.name == name && a.major == spec.major);
            let has = directory.numbers.values();
            let has = has.filter(|a| a.provider.is(&provider)).count();
            if has >= interop_limits::MAX_APIS as usize {
                return Err(Error::new(status::LIMIT, "a plugin offers at most 64 APIs"));
            }
            writer.0 += 1;
            let api = Arc::new(Api {
                number: writer.0,
                name: name.to_owned(),
                major: spec.major,
                minor: spec.minor,
                later: spec.later,
                functions,
                run: spec.run,
                user: UserData::new(plugin, spec.user, spec.drop, "dropping an API's data"),
                provider,
                told: AtomicBool::new(false),
            });
            directory.insert(&api);
            self.interop.directory.store(Arc::new(directory));
            (api, old)
        };
        self.end_apis(&old);
        if api.provider.runs() && self.is_running() {
            self.tell_api(&api, true);
        }
        Ok(api.number)
    }

    /// `interop.withdraw`.
    pub(crate) fn withdraw_api(&self, plugin: &Plugin, number: u64) -> Result<()> {
        if self.withdraw_apis(|a| a.number == number && a.provider.plugin.local == plugin.local) {
            Ok(())
        } else {
            Err(Error::not_found("no API of this plugin with that handle"))
        }
    }

    /// Withdraws the APIs `which` names; whether there were any.
    fn withdraw_apis(&self, which: impl Fn(&Api) -> bool) -> bool {
        let old = {
            let _writer = self.interop.lock();
            let current = self.interop.directory.load();
            if !current.numbers.values().any(|a| which(a)) {
                return false;
            }
            let mut directory = Directory::clone(&current);
            let old = directory.take(which);
            self.interop.directory.store(Arc::new(directory));
            old
        };
        self.end_apis(&old);
        true
    }

    /// Ends the calls that wait for APIs that left the directory, and tells the others. The
    /// data of an API is freed once no call runs in it.
    fn end_apis(&self, apis: &[Arc<Api>]) {
        if apis.is_empty() {
            return;
        }
        later::providers_gone(self, apis);
        for api in apis {
            self.tell_api(api, false);
        }
    }

    /// Tells the other plugins that an API came or went, once per change.
    fn tell_api(&self, api: &Api, added: bool) {
        if api.told.swap(added, Ordering::AcqRel) == added {
            return;
        }
        let kind = if added {
            event::PLUGIN_API_ADDED
        } else {
            event::PLUGIN_API_REMOVED
        };
        let Some(slot) = bus::Slot::of(kind).filter(|_| self.events.wants(kind)) else {
            return;
        };
        let provider = &api.provider;
        let except = provider.hosted.is_none().then_some(provider.plugin.local);
        self.fire(slot, kind, None, except, false, &mut |c: &mut bool,
                                                         _: &mut Conv,
                                                         h: bus::Handlers<
            '_,
        >| {
            record!(
                h,
                c,
                kind,
                ev::PluginApiEvent {
                    name: abi::Str::new(&api.name),
                    plugin: abi::Str::new(provider.id()),
                    major: api.major,
                    minor: api.minor,
                }
            );
        });
    }

    /// Tells the others of the APIs of a plugin that was enabled or disabled, and of the plugins
    /// it hosts, which run only while it does; the calls that wait for one that was disabled end.
    pub(crate) fn tell_apis(&self, local: u32, added: bool) {
        let directory = self.interop.directory.load_full();
        let changed = |a: &&Arc<Api>| {
            let plugin = &a.provider.plugin;
            let hosted = plugin.parent.as_ref().is_some_and(|p| p.local == local);
            (plugin.local == local || hosted) && a.provider.runs() == added
        };
        let apis: Vec<Arc<Api>> = directory
            .numbers
            .values()
            .filter(changed)
            .cloned()
            .collect();
        if !added && !apis.is_empty() {
            later::providers_gone(self, &apis);
        }
        for api in &apis {
            self.tell_api(api, added);
        }
    }

    /// Withdraws the APIs of a plugin that stays (a crashed child).
    pub(crate) fn withdraw_apis_of(&self, local: u32) {
        self.withdraw_apis(|a| a.provider.plugin.local == local);
    }

    /// Drops what a plugin that goes away has here: its APIs, its open calls (without a reply),
    /// the identities of the plugins it hosts and its rights.
    pub(crate) fn drop_interop(&self, local: u32) {
        self.close_identities(|_, i| i.host == local);
        self.withdraw_apis_of(local);
        later::callers_gone(self, |who| who.plugin.local == local);
        let rights = {
            let _writer = self.interop.lock();
            let mut rights = HashMap::clone(&self.interop.rights.load());
            let had = rights.remove(&local).is_some();
            had.then(|| self.interop.rights.swap(Arc::new(rights)))
        };
        drop(rights);
        self.interop.forget_refusals(local);
    }

    /// `hosting.open_identity`.
    pub(crate) fn open_identity(&self, plugin: &Plugin, name: &str) -> Result<u32> {
        let id = hosted_id(name);
        if !loader::valid_id(&id) {
            return Err(Error::invalid(
                "the name of a hosted plugin has 1 to 64 characters",
            ));
        }
        let taken = |by: &str| {
            log::warn!(
                "{name} cannot offer or call functions of other plugins: {by} has the id {id}"
            );
            Error::invalid(format!("{by} has the id {id}"))
        };
        let number = {
            let mut writer = self.interop.lock();
            let mut identities = HashMap::clone(&self.interop.identities.load());
            if identities.values().any(|i| i.id == id) {
                drop(writer);
                return Err(taken("another hosted plugin"));
            }
            if identities.len() >= hosting_limits::MAX_HOSTED_PLUGINS as usize {
                return Err(Error::new(status::LIMIT, "too many hosted plugins"));
            }
            writer.1 = writer.1.wrapping_add(1).max(1);
            let identity = Identity {
                host: plugin.local,
                id: id.clone(),
                closed: AtomicBool::new(false),
            };
            identities.insert(writer.1, Arc::new(identity));
            self.interop.identities.store(Arc::new(identities));
            writer.1
        };
        // After it is there: a plugin that is added meanwhile looks for it under the lock of
        // the plugin list ([`Inner::is_hosted_id`]), so one of the two sees the other.
        let used = self
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p.id() == id && !p.removed.load(Ordering::Acquire));
        if used {
            self.close_identities(|n, _| n == number);
            return Err(taken("another plugin"));
        }
        Ok(number)
    }

    /// Whether a hosted plugin has the id `id`.
    pub(crate) fn is_hosted_id(&self, id: &str) -> bool {
        self.interop.identities.load().values().any(|i| i.id == id)
    }

    /// `hosting.close_identity`.
    pub(crate) fn close_identity(&self, plugin: &Plugin, identity: u32) -> Result<()> {
        if self.close_identities(|n, i| n == identity && i.host == plugin.local) {
            Ok(())
        } else {
            Err(Error::not_found(
                "no identity of this plugin with that number",
            ))
        }
    }

    /// Ends the identities `which` names, their APIs and their calls; whether there were any.
    fn close_identities(&self, which: impl Fn(u32, &Identity) -> bool) -> bool {
        let closed: Vec<Arc<Identity>> = {
            let _writer = self.interop.lock();
            let mut identities = HashMap::clone(&self.interop.identities.load());
            let closed: Vec<_> = identities
                .extract_if(|n, i| which(*n, i))
                .map(|(_, i)| i)
                .collect();
            if closed.is_empty() {
                return false;
            }
            for identity in &closed {
                identity.closed.store(true, Ordering::Release);
            }
            self.interop.identities.store(Arc::new(identities));
            closed
        };
        let is_closed =
            |who: &Who| (who.hosted.as_ref()).is_some_and(|h| h.closed.load(Ordering::Acquire));
        self.withdraw_apis(|a| is_closed(&a.provider));
        later::callers_gone(self, is_closed);
        drop(closed);
        true
    }

    /// `hosting.set_child_rights`.
    pub(crate) fn set_child_rights(&self, child: &Plugin, rights: &ChildRights) -> Result<()> {
        if (rights.size as usize) < size_of::<ChildRights>() {
            return Err(Error::invalid("the record of the rights is too small"));
        }
        // SAFETY: the record and its strings are valid for the call.
        let (names, grant) = unsafe { (rights.rights.as_slice(), str_arg(rights.grant)?) };
        if names.len() > hosting_limits::MAX_CHILD_RIGHTS as usize {
            return Err(Error::new(status::LIMIT, "a child has at most 1024 rights"));
        }
        if grant.len() > MAX_NAME || grant.contains(char::is_control) {
            return Err(Error::invalid("the command is no line of at most 64 bytes"));
        }
        let mut new = Rights {
            grant: grant.to_owned(),
            ..Rights::default()
        };
        for name in names {
            // SAFETY: as above.
            let name = unsafe { str_arg(*name) }?;
            if name.is_empty() || name.len() > MAX_RIGHT {
                return Err(Error::invalid("the name of a right has 1 to 128 bytes"));
            }
            if let Some(id) = name.strip_prefix(CALL_RIGHT) {
                new.calls.insert(id.to_owned());
            }
            new.all.insert(name.to_owned());
        }
        {
            let _writer = self.interop.lock();
            let mut all = HashMap::clone(&self.interop.rights.load());
            all.insert(child.local, Arc::new(new));
            self.interop.rights.store(Arc::new(all));
        }
        // What is still refused is told anew.
        self.interop.forget_refusals(child.local);
        Ok(())
    }

    /// Gives up the later calls that wait too long ([`later`]); called every tick, one atomic
    /// load while there are none.
    #[inline]
    pub(crate) fn expire_later_calls(&self) {
        if self.interop.later.any() {
            later::expire(self, soulshale_platform::time::now());
        }
    }

    /// Drops the open calls (shutdown).
    pub(crate) fn clear_later_calls(&self) {
        later::callers_gone(self, |_| true);
    }
}

impl Interop {
    fn lock(&self) -> impl std::ops::DerefMut<Target = (u64, u32)> + '_ {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget_refusals(&self, local: u32) {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(caller, _)| *caller != local);
    }
}

impl Directory {
    fn insert(&mut self, api: &Arc<Api>) {
        self.numbers.insert(api.number, Arc::clone(api));
        let versions = self.names.entry(api.name.clone()).or_default();
        versions.push(Arc::clone(api));
        versions.sort_unstable_by_key(|a| a.major);
    }

    /// Takes out the APIs `which` names.
    fn take(&mut self, which: impl Fn(&Api) -> bool) -> Vec<Arc<Api>> {
        let taken: Vec<_> = self
            .numbers
            .extract_if(|_, a| which(a))
            .map(|(_, a)| a)
            .collect();
        for api in &taken {
            if let Some(versions) = self.names.get_mut(&api.name) {
                versions.retain(|a| a.number != api.number);
                if versions.is_empty() {
                    self.names.remove(&api.name);
                }
            }
        }
        taken
    }
}

#[cfg(test)]
pub(crate) mod tests;
