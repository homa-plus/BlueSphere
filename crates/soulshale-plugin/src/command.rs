//! Commands: trees built like Brigadier's builders, run on the owner of their sender.
//!
//! Callbacks that use the plugin's state name the plugin type on their node
//! (`Command::<Self>::literal(..)`), so the compiler knows what `this` is.
//!
//! ```no_run
//! # use soulshale_plugin::prelude::*;
//! # struct P;
//! # impl Plugin for P { fn load(load: &mut Load<Self>) -> Result<Self> {
//! load.command(
//!     Command::literal("heal")
//!         .requires("myplugin.heal")
//!         .then(Command::argument("target", ArgType::Player).executes(|_, ctx, inv| {
//!             for player in inv.players("target") {
//!                 ctx.entity(player).set_health(20.0)?;
//!             }
//!             Ok(1)
//!         })),
//! )?;
//! # Ok(P) } }
//! ```

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "bounds of 64-bit integer arguments travel as f64, as in Brigadier"
)]

use std::any::Any;
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use soulshale_abi::commands::{self as cmd, arg, node};
use soulshale_abi::{self as abi, BlockPos, ListSink, Status, Uuid, Vec3, WorldHandle, status};

use crate::ctx::Ctx;
use crate::entry::{Mode, Serialized, guard, is_plugin};
use crate::error::{Error, ErrorCode, Result};
use crate::raw;
use crate::text::{Text, str};

/// The type of a command argument.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ArgType {
    /// `true` or `false`.
    Bool,
    /// A 32-bit integer with optional bounds.
    Integer {
        /// Lower bound.
        min: Option<i32>,
        /// Upper bound.
        max: Option<i32>,
    },
    /// A 64-bit integer with optional bounds.
    Long {
        /// Lower bound.
        min: Option<i64>,
        /// Upper bound.
        max: Option<i64>,
    },
    /// A 32-bit float with optional bounds.
    Float {
        /// Lower bound.
        min: Option<f32>,
        /// Upper bound.
        max: Option<f32>,
    },
    /// A 64-bit float with optional bounds.
    Double {
        /// Lower bound.
        min: Option<f64>,
        /// Upper bound.
        max: Option<f64>,
    },
    /// One word.
    Word,
    /// A word or a quoted string.
    String,
    /// The rest of the input.
    GreedyString,
    /// One player: a name or a selector like `@p`.
    Player,
    /// Players: names or selectors like `@a`.
    Players,
    /// A block position; relative coordinates (`~ ~1 ~`) are resolved.
    BlockPos,
    /// One entity: a selector or a UUID.
    Entity,
    /// Entities: a selector or a UUID.
    Entities,
    /// A position; relative and local coordinates are resolved.
    Vec3,
    /// A rotation (yaw and pitch).
    Rotation,
    /// A resource location like `minecraft:stone`.
    Identifier,
    /// A block state with optional NBT, e.g. `oak_log[axis=x]`.
    BlockState,
    /// An item with optional components.
    ItemStack,
    /// A text component.
    Component,
    /// An SNBT compound.
    NbtCompound,
    /// A game mode.
    GameMode,
    /// A duration like `5s` in ticks.
    Time,
    /// A UUID.
    Uuid,
    /// A loaded world by its dimension id ([`Invocation::world_arg`]). Needs a host with
    /// commands 1.8, as all types below.
    World,
    /// A position whose whole numbers stay on the block corner ([`Invocation::vec3`]).
    FinePosition,
    /// An existing entry of a registry the client knows, e.g. `minecraft:enchantment`
    /// ([`Invocation::string`]: the entry's id).
    Resource(&'static str),
    /// A key of any registry, not checked against its entries ([`Invocation::string`]).
    ResourceKey(&'static str),
    /// A named chat colour ([`Invocation::int`]: 0 black ..= 15 white).
    NamedColor,
    /// A colour as six hex digits ([`Invocation::int`]: `0xRRGGBB`).
    HexColor,
    /// An item predicate as typed ([`Invocation::string`]).
    ItemPredicate,
    /// A block predicate as typed ([`Invocation::string`]).
    BlockPredicate,
    /// An integer range like `1..5` ([`Invocation::range`]).
    IntegerRange,
    /// A number range like `0.5..2` ([`Invocation::range`]).
    DoubleRange,
    /// The rest of the input as a chat message signed by the client ([`Invocation::string`]:
    /// a JSON text component, selectors resolved).
    SignedMessage,
    /// A scoreboard display slot ([`Invocation::int`]: its protocol id).
    ScoreboardDisplaySlot,
    /// An objective criterion ([`Invocation::string`]).
    ObjectiveCriteria,
    /// A yaw in degrees, `~` relative to the sender ([`Invocation::float`]).
    Angle,
    /// Axes like `xz` ([`Invocation::int`]: bits 1 `x`, 2 `y`, 4 `z`).
    Axes,
    /// A block column `x z` ([`Invocation::block_pos`], `y` 0).
    ColumnBlockPos,
    /// A column position `x z` ([`Invocation::vec3`], `y` 0).
    ColumnFinePosition,
    /// Player profiles: selected players or a name ([`Invocation::entities`]: their UUIDs).
    PlayerProfiles,
    /// A structure mirror ([`Invocation::int`]: 0 `none`, 1 `left_right`, 2 `front_back`).
    TemplateMirror,
    /// A structure rotation ([`Invocation::int`]: 0 `none`, 1 `clockwise_90`, 2 `180`, 3
    /// `counterclockwise_90`).
    TemplateRotation,
    /// A heightmap type ([`Invocation::string`]).
    Heightmap,
    /// An entity anchor ([`Invocation::int`]: 0 `feet`, 1 `eyes`).
    EntityAnchor,
    /// A text style as typed ([`Invocation::string`]).
    Style,
}

impl ArgType {
    fn encode(self) -> (u32, Option<f64>, Option<f64>) {
        match self {
            ArgType::Bool => (arg::BOOL, None, None),
            ArgType::Integer { min, max } => (arg::INTEGER, min.map(f64::from), max.map(f64::from)),
            ArgType::Long { min, max } => (arg::LONG, min.map(|v| v as f64), max.map(|v| v as f64)),
            ArgType::Float { min, max } => (arg::FLOAT, min.map(f64::from), max.map(f64::from)),
            ArgType::Double { min, max } => (arg::DOUBLE, min, max),
            ArgType::Word => (arg::WORD, None, None),
            ArgType::String => (arg::STRING, None, None),
            ArgType::GreedyString => (arg::GREEDY_STRING, None, None),
            ArgType::Player => (arg::PLAYER, None, None),
            ArgType::Players => (arg::PLAYERS, None, None),
            ArgType::BlockPos => (arg::BLOCK_POS, None, None),
            ArgType::Entity => (arg::ENTITY, None, None),
            ArgType::Entities => (arg::ENTITIES, None, None),
            ArgType::Vec3 => (arg::VEC3, None, None),
            ArgType::Rotation => (arg::ROTATION, None, None),
            ArgType::Identifier => (arg::IDENTIFIER, None, None),
            ArgType::BlockState => (arg::BLOCK_STATE, None, None),
            ArgType::ItemStack => (arg::ITEM_STACK, None, None),
            ArgType::Component => (arg::COMPONENT, None, None),
            ArgType::NbtCompound => (arg::NBT_COMPOUND, None, None),
            ArgType::GameMode => (arg::GAME_MODE, None, None),
            ArgType::Time => (arg::TIME, None, None),
            ArgType::Uuid => (arg::UUID, None, None),
            ArgType::World => (arg::WORLD, None, None),
            ArgType::FinePosition => (arg::FINE_POSITION, None, None),
            ArgType::Resource(_) => (arg::RESOURCE, None, None),
            ArgType::ResourceKey(_) => (arg::RESOURCE_KEY, None, None),
            ArgType::NamedColor => (arg::NAMED_COLOR, None, None),
            ArgType::HexColor => (arg::HEX_COLOR, None, None),
            ArgType::ItemPredicate => (arg::ITEM_PREDICATE, None, None),
            ArgType::BlockPredicate => (arg::BLOCK_PREDICATE, None, None),
            ArgType::IntegerRange => (arg::INTEGER_RANGE, None, None),
            ArgType::DoubleRange => (arg::DOUBLE_RANGE, None, None),
            ArgType::SignedMessage => (arg::SIGNED_MESSAGE, None, None),
            ArgType::ScoreboardDisplaySlot => (arg::SCOREBOARD_DISPLAY_SLOT, None, None),
            ArgType::ObjectiveCriteria => (arg::OBJECTIVE_CRITERIA, None, None),
            ArgType::Angle => (arg::ANGLE, None, None),
            ArgType::Axes => (arg::AXES, None, None),
            ArgType::ColumnBlockPos => (arg::COLUMN_BLOCK_POS, None, None),
            ArgType::ColumnFinePosition => (arg::COLUMN_FINE_POSITION, None, None),
            ArgType::PlayerProfiles => (arg::PLAYER_PROFILES, None, None),
            ArgType::TemplateMirror => (arg::TEMPLATE_MIRROR, None, None),
            ArgType::TemplateRotation => (arg::TEMPLATE_ROTATION, None, None),
            ArgType::Heightmap => (arg::HEIGHTMAP, None, None),
            ArgType::EntityAnchor => (arg::ENTITY_ANCHOR, None, None),
            ArgType::Style => (arg::STYLE, None, None),
        }
    }
}

type Exec<P, M> =
    dyn Fn(<M as Mode<P>>::This<'_>, &Ctx<'_>, &Invocation<'_>) -> Result<i32> + Send + Sync;
type Suggest<P, M> = dyn Fn(<M as Mode<P>>::This<'_>, &Ctx<'_>, &SuggestRequest<'_>) -> Result<Vec<String>>
    + Send
    + Sync;

enum Kind {
    Literal(String),
    Argument(String, ArgType),
}

/// A command node with its children.
pub struct Command<P, M = Serialized>
where
    M: Mode<P>,
    P: 'static,
{
    kind: Kind,
    level: u8,
    permission: Option<String>,
    executes: Option<Box<Exec<P, M>>>,
    suggests: Option<Box<Suggest<P, M>>>,
    async_suggestions: bool,
    children: Vec<Command<P, M>>,
}

impl<P: 'static, M: Mode<P>> std::fmt::Debug for Command<P, M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match &self.kind {
            Kind::Literal(n) | Kind::Argument(n, _) => n,
        };
        f.debug_struct("Command")
            .field("name", name)
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}

impl<P: Send + 'static, M: Mode<P>> Command<P, M> {
    fn node(kind: Kind) -> Self {
        Command {
            kind,
            level: 0,
            permission: None,
            executes: None,
            suggests: None,
            async_suggestions: false,
            children: Vec::new(),
        }
    }

    /// A literal word.
    pub fn literal(name: &str) -> Self {
        Command::node(Kind::Literal(name.to_owned()))
    }

    /// An argument.
    pub fn argument(name: &str, ty: ArgType) -> Self {
        Command::node(Kind::Argument(name.to_owned(), ty))
    }

    /// Adds a child node.
    #[must_use]
    pub fn then(mut self, child: Command<P, M>) -> Self {
        self.children.push(child);
        self
    }

    /// Requires an operator level (0 to 4).
    #[must_use]
    pub fn requires_level(mut self, level: u8) -> Self {
        self.level = level;
        self
    }

    /// Requires a permission node.
    #[must_use]
    pub fn requires(mut self, node: &str) -> Self {
        self.permission = Some(node.to_owned());
        self
    }

    /// Runs `f` when the command ends at this node; its value is the command's result. An
    /// error's message is sent to the sender.
    #[must_use]
    pub fn executes<F>(mut self, f: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &Invocation<'_>) -> Result<i32> + Send + Sync + 'static,
    {
        self.executes = Some(Box::new(f));
        self
    }

    /// Suggests values for this argument. They replace what is typed of the argument from its
    /// start, or from where [`SuggestRequest::set_start`] says; those that do not continue the
    /// text typed there are left out. An error gives no suggestions.
    ///
    /// The context owns no world: calls on blocks and entities fail with
    /// [`ErrorCode::WrongOwner`], so a provider answers from the plugin's state and the request.
    #[must_use]
    pub fn suggests<F>(mut self, f: F) -> Self
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &SuggestRequest<'_>) -> Result<Vec<String>>
            + Send
            + Sync
            + 'static,
    {
        self.suggests = Some(Box::new(f));
        self
    }

    /// [`Command::suggests`] off the tick, for a provider that takes long or waits (a file, a
    /// database): the command gets [`Command::async_suggestions`]. The provider gets no
    /// context, so it cannot reach a world.
    #[must_use]
    pub fn suggests_async<F>(self, f: F) -> Self
    where
        F: Fn(M::This<'_>, &SuggestRequest<'_>) -> Result<Vec<String>> + Send + Sync + 'static,
    {
        self.suggests(move |this, _, request| f(this, request))
            .async_suggestions()
    }

    /// Runs the suggestion providers of the whole command off the tick, on a thread of the
    /// server, so that a slow one holds up no world. Call it on the command's first literal.
    ///
    /// A serialized plugin ([`Plugin`](crate::Plugin)) runs one callback at a time: while its
    /// provider runs, its other callbacks wait, and the worlds that call them too. Providers
    /// that wait belong into a [`ConcurrentPlugin`](crate::ConcurrentPlugin).
    #[must_use]
    pub fn async_suggestions(mut self) -> Self {
        self.async_suggestions = true;
        self
    }
}

/// The callbacks of one registered tree, numbered from 1 in the nodes.
struct Tree<P: 'static, M: Mode<P>> {
    execs: Vec<Box<Exec<P, M>>>,
    suggests: Vec<Box<Suggest<P, M>>>,
}

/// What `user` of a registered tree points to. The host may still use that pointer after the
/// command is removed, so a slot is never freed: it is emptied and used again by the next
/// command.
#[derive(Default)]
struct Slot(RwLock<Filled>);

/// The tree in a slot.
#[derive(Default)]
struct Filled {
    /// Its callbacks have the numbers after this one. A tree that uses the slot again gets
    /// others than the one before, so a late call of a removed command finds nothing.
    base: u32,
    /// How many numbers it has.
    len: u32,
    /// The [`Tree`]; `None` in a free slot.
    tree: Option<Arc<dyn Any + Send + Sync>>,
}

/// The highest number of a callback.
const MAX_NUMBER: u32 = 0xffff;

impl Slot {
    /// Puts a tree with `len` numbers in; the number before its first one.
    fn fill(&self, tree: Arc<dyn Any + Send + Sync>, len: u32) -> u32 {
        let mut filled = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let next = filled.base + filled.len;
        let base = if next + len > MAX_NUMBER { 0 } else { next };
        *filled = Filled {
            base,
            len,
            tree: Some(tree),
        };
        base
    }

    /// Takes the tree out, to drop it once no lock is held (a plugin's values may do anything
    /// when they are dropped).
    fn clear(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        let mut filled = self.0.write().unwrap_or_else(PoisonError::into_inner);
        filled.tree.take()
    }

    /// The tree and the place of callback `number` in it.
    fn find<T: Any + Send + Sync>(&self, number: u32) -> Option<(Arc<T>, usize)> {
        let filled = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let place = number.checked_sub(filled.base + 1)?;
        let tree = Arc::clone(filled.tree.as_ref()?).downcast().ok()?;
        Some((tree, usize::try_from(place).ok()?))
    }
}

/// The slots of the plugin's commands.
struct Slots {
    /// Those in use, with the names of their commands.
    used: Vec<(String, &'static Slot)>,
    free: Vec<&'static Slot>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots {
    used: Vec::new(),
    free: Vec::new(),
});

/// Registers a tree of the running plugin ([`Ctx::command`]).
pub(crate) fn add<P: Send + 'static, M: Mode<P>>(command: Command<P, M>) -> Result<()> {
    if !is_plugin::<P, M>() {
        return Err(Error::new(
            ErrorCode::InvalidArgument,
            "the command is not one of this plugin's type: name it, `Command::<Self>::literal(..)`, \
             in a concurrent plugin `Command::<Self, Concurrent>::literal(..)`",
        ));
    }
    let Kind::Literal(name) = &command.kind else {
        return Err(Error::new(
            ErrorCode::InvalidArgument,
            "a command starts with a literal",
        ));
    };
    remove(name)?;
    register(command)
}

/// Removes the plugin's commands of a name ([`Ctx::remove_command`]).
pub(crate) fn remove(name: &str) -> Result<bool> {
    let mut trees = Vec::new();
    let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let removed = raw::commands::remove(name)?;
    let Slots { used, free } = &mut *slots;
    used.retain(|(n, slot)| {
        let keep = n != name;
        if !keep {
            trees.extend(slot.clear());
            free.push(slot);
        }
        keep
    });
    drop(slots);
    drop(trees);
    Ok(removed)
}

/// Drops the handlers of all commands when the plugin is disabled: the host calls none of them
/// any more, and the library with its slots stays in memory. One that runs is dropped when it ends.
pub(crate) fn clear() {
    let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let used = std::mem::take(&mut slots.used);
    let trees: Vec<_> = used.iter().filter_map(|(_, slot)| slot.clear()).collect();
    slots.free.extend(used.into_iter().map(|(_, slot)| slot));
    drop(slots);
    drop(trees);
}

/// Registers a tree.
pub(crate) fn register<P: Send + 'static, M: Mode<P>>(command: Command<P, M>) -> Result<()> {
    let (Kind::Literal(name) | Kind::Argument(name, _)) = &command.kind;
    let root = name.clone();
    let mut flags = 0;
    let mut names: Vec<(String, Option<String>)> = Vec::new();
    let mut registries: Vec<abi::Str> = Vec::new();
    let mut nodes = Vec::new();
    let mut tree = Tree::<P, M> {
        execs: Vec::new(),
        suggests: Vec::new(),
    };
    let mut queue = vec![(cmd::node_index::ROOT, command)];
    while let Some((parent, c)) = queue.pop() {
        if c.async_suggestions {
            flags |= cmd::command_flag::ASYNC_SUGGEST;
        }
        let index = u32::try_from(nodes.len()).map_err(|_| Error::msg("command tree too large"))?;
        let (kind, name, ty) = match c.kind {
            Kind::Literal(name) => (node::LITERAL, name, (arg::BOOL, None, None)),
            Kind::Argument(name, ty) => {
                if let ArgType::Resource(r) | ArgType::ResourceKey(r) = ty {
                    registries.resize(nodes.len(), abi::Str::EMPTY);
                    registries.push(abi::Str::new(r));
                }
                (node::ARGUMENT, name, ty.encode())
            }
        };
        let executes = c.executes.map_or(0, |f| {
            tree.execs.push(f);
            u32::try_from(tree.execs.len()).unwrap_or(0)
        });
        let suggests = c.suggests.map_or(0, |f| {
            tree.suggests.push(f);
            u32::try_from(tree.suggests.len()).unwrap_or(0)
        });
        nodes.push(cmd::CommandNode {
            parent,
            kind,
            name: abi::Str::EMPTY,
            arg_type: ty.0,
            has_min: u32::from(ty.1.is_some()),
            min: ty.1.unwrap_or(0.0),
            has_max: u32::from(ty.2.is_some()),
            max: ty.2.unwrap_or(0.0),
            level: u32::from(c.level),
            permission: abi::Str::EMPTY,
            executes,
            suggests,
        });
        names.push((name, c.permission));
        for child in c.children.into_iter().rev() {
            queue.push((index, child));
        }
    }
    for (node, (name, permission)) in nodes.iter_mut().zip(&names) {
        node.name = abi::Str::new(name);
        node.permission = permission.as_deref().map_or(abi::Str::EMPTY, abi::Str::new);
    }
    let len = tree.execs.len().max(tree.suggests.len());
    let len = u32::try_from(len)
        .ok()
        .filter(|&len| len <= MAX_NUMBER)
        .ok_or_else(|| Error::msg("command tree too large"))?;
    let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let slot = slots.free.pop();
    let slot = slot.unwrap_or_else(|| Box::leak(Box::default()));
    let base = slot.fill(Arc::new(tree), len);
    for node in &mut nodes {
        for number in [&mut node.executes, &mut node.suggests] {
            if *number != 0 {
                *number += base;
            }
        }
    }
    let spec = cmd::CommandSpec {
        size: soulshale_abi::size_of::<cmd::CommandSpec>(),
        nodes: abi::Items::new(&nodes),
        execute: execute::<P, M>,
        suggest: Some(suggest::<P, M>),
        user: std::ptr::from_ref(slot).cast_mut().cast(),
        flags,
        registries: abi::Items::new(&registries),
    };
    // SAFETY: the functions match the slot in `user`, which is never freed.
    let added = unsafe { raw::commands::add(&spec) };
    let refused = if added.is_ok() {
        slots.used.push((root, slot));
        None
    } else {
        slots.free.push(slot);
        slot.clear()
    };
    drop(slots);
    drop(refused);
    added
}

unsafe extern "C" fn execute<P: Send + 'static, M: Mode<P>>(
    user: *mut c_void,
    ctx: abi::Ctx,
    invocation: *const cmd::CommandInvocation,
    result: *mut i32,
) -> Status {
    guard(|| {
        // SAFETY: the host passes records valid for the call; `user` is the slot of the tree,
        // which is never freed.
        let (slot, raw, result) =
            unsafe { (&*user.cast::<Slot>(), invocation.as_ref(), result.as_mut()) };
        let (Some(raw), Some(result)) = (raw, result) else {
            return status::INVALID_ARGUMENT;
        };
        let invocation = Invocation { raw };
        let ctx = Ctx::new(ctx);
        let Some((tree, index)) = slot.find::<Tree<P, M>>(raw.command) else {
            return status::NOT_FOUND;
        };
        let Some(f) = tree.execs.get(index) else {
            return status::NOT_FOUND;
        };
        match M::with(|this| f(this, &ctx, &invocation)) {
            Some(Ok(value)) => {
                *result = value;
                status::OK
            }
            Some(Err(e)) => {
                let message = e.message().map_or_else(|| e.to_string(), str::to_owned);
                let _ = invocation.reply(&Text::plain(message));
                *result = 0;
                status::OK
            }
            None => status::WRONG_PHASE,
        }
    })
}

unsafe extern "C" fn suggest<P: Send + 'static, M: Mode<P>>(
    user: *mut c_void,
    ctx: abi::Ctx,
    request: *const cmd::SuggestRequest,
    sink: *const ListSink<abi::Str>,
) -> Status {
    guard(|| {
        // SAFETY: as in `execute`.
        let (slot, Some(sink)) = (unsafe { (&*user.cast::<Slot>(), sink.as_ref()) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: the first field is the record size. Only borrow fields within that
        // size, never the extended record itself on hosts before 1.6.
        let (number, request, start) = unsafe {
            let raw = request;
            let size = raw.cast::<u32>().as_ref().copied().unwrap_or(0) as usize;
            if size < std::mem::offset_of!(cmd::SuggestRequest, has_rotation) {
                return status::INVALID_ARGUMENT;
            }
            let rotation = (size >= std::mem::offset_of!(cmd::SuggestRequest, start)
                && (*raw).has_rotation != 0)
                .then(|| ((*raw).yaw, (*raw).pitch));
            let start = if size
                >= std::mem::offset_of!(cmd::SuggestRequest, start) + size_of::<*mut u32>()
            {
                (*raw).start.as_mut()
            } else {
                None
            };
            (
                (*raw).provider,
                SuggestRequest {
                    sender: (*raw).sender,
                    remaining: str((*raw).remaining),
                    args: (*raw).args,
                    rotation,
                    start: start.is_some().then(Cell::default),
                },
                start,
            )
        };
        let ctx = Ctx::new(ctx);
        let Some((tree, index)) = slot.find::<Tree<P, M>>(number) else {
            return status::NOT_FOUND;
        };
        let Some(f) = tree.suggests.get(index) else {
            return status::NOT_FOUND;
        };
        let list = M::with(|this| f(this, &ctx, &request));
        if let (Some(start), Some(offset)) = (start, &request.start) {
            *start = offset.get();
        }
        for s in list.and_then(Result::ok).unwrap_or_default() {
            let s = abi::Str::new(&s);
            // SAFETY: the host's sink is valid for the call and copies the string.
            unsafe { (sink.push)(sink.state, &raw const s) };
        }
        status::OK
    })
}

/// Who runs a command.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Sender {
    /// The console.
    Console,
    /// A player.
    Player(Uuid),
    /// A command block at a position.
    CommandBlock(WorldHandle, Vec3),
    /// An entity (`/execute as`).
    Entity(Uuid),
}

/// The arguments of a command.
trait Args {
    fn raw_args(&self) -> abi::Items<cmd::CommandArg>;
    fn raw_sender(&self) -> *const cmd::Sender;

    fn find(&self, name: &str) -> Option<&cmd::CommandArg> {
        let items = self.raw_args();
        // They are `size` bytes apart (a newer host's records are longer); none when the host's
        // records are shorter than this SDK's.
        let stride = if items.len == 0 {
            0
        } else {
            // SAFETY: the host's array of `len` records is valid for the call.
            unsafe { (*items.ptr).size as usize }
        };
        let len = if stride >= size_of::<cmd::CommandArg>()
            && stride.is_multiple_of(align_of::<cmd::CommandArg>())
        {
            items.len
        } else {
            0
        };
        (0..len)
            // SAFETY: element `i` starts `i * stride` bytes in; it and its name are valid for
            // the call.
            .map(|i| unsafe { &*items.ptr.byte_add(i * stride) })
            // SAFETY: the host's names are valid for the call.
            .find(|a| unsafe { str(a.name) } == name)
    }

    /// The sender; an unknown one (the console's rights) when the host's record is too short.
    fn sender_record(&self) -> cmd::Sender {
        let raw = self.raw_sender();
        let mut record = cmd::Sender {
            size: 0,
            kind: cmd::sender::CONSOLE,
            entity: Uuid::from_u128(0),
            world: WorldHandle::NONE,
            pos: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            answer: 0,
        };
        if raw.is_null() {
            return record;
        }
        // Before 1.9 the record ends before `answer`.
        let short = std::mem::offset_of!(cmd::Sender, answer);
        // SAFETY: the host's record is valid for the call and as long as its first field says;
        // `record` has room for a whole one, whose bytes are all plain numbers.
        unsafe {
            let size = (&raw const (*raw).size).read() as usize;
            if size >= short {
                let whole = size_of::<cmd::Sender>();
                let len = if size >= whole { whole } else { short };
                raw.cast::<u8>()
                    .copy_to_nonoverlapping((&raw mut record).cast(), len);
            }
        }
        record
    }
}

macro_rules! args_api {
    ($t:ident) => {
        impl $t<'_> {
            /// A `Bool` argument.
            pub fn bool(&self, name: &str) -> Option<bool> {
                self.find(name).map(|a| a.integer != 0)
            }

            /// An integer argument (`Integer`, `Long`, `Time`).
            pub fn int(&self, name: &str) -> Option<i64> {
                self.find(name).map(|a| a.integer)
            }

            /// A floating point argument (`Float`, `Double`).
            pub fn float(&self, name: &str) -> Option<f64> {
                self.find(name).map(|a| a.number)
            }

            /// A text argument (words, strings, identifiers, states, items, components, SNBT,
            /// game modes, UUIDs) as typed.
            pub fn string(&self, name: &str) -> Option<&str> {
                // SAFETY: the host's strings are valid for the call.
                self.find(name).map(|a| unsafe { str(a.text) })
            }

            /// The players of a `Player` or `Players` argument.
            pub fn players(&self, name: &str) -> Vec<Uuid> {
                self.entities(name)
            }

            /// The entities of an `Entity` or `Entities` argument.
            pub fn entities(&self, name: &str) -> Vec<Uuid> {
                self.find(name)
                    // SAFETY: the host's list is valid for the call.
                    .map(|a| unsafe { a.entities.as_slice() }.to_vec())
                    .unwrap_or_default()
            }

            /// A `BlockPos` argument.
            pub fn block_pos(&self, name: &str) -> Option<BlockPos> {
                self.find(name).map(|a| a.pos)
            }

            /// A `Vec3`, `FinePosition` or `ColumnFinePosition` argument, or a `Rotation` as
            /// (yaw, pitch, 0).
            pub fn vec3(&self, name: &str) -> Option<Vec3> {
                self.find(name).map(|a| a.vec)
            }

            /// The world of a `World` argument.
            pub fn world_arg(&self, name: &str) -> Option<WorldHandle> {
                self.find(name).filter(|a| a.kind == arg::WORLD).map(|a| {
                    let bits = a.integer.cast_unsigned();
                    WorldHandle {
                        index: bits as u32,
                        generation: (bits >> 32) as u32,
                    }
                })
            }

            /// The bounds of an `IntegerRange` or `DoubleRange` argument; infinite when open.
            pub fn range(&self, name: &str) -> Option<(f64, f64)> {
                self.find(name).map(|a| (a.vec.x, a.vec.y))
            }

            /// Who runs the command.
            pub fn sender(&self) -> Sender {
                let s = self.sender_record();
                match s.kind {
                    cmd::sender::PLAYER => Sender::Player(s.entity),
                    cmd::sender::COMMAND_BLOCK => Sender::CommandBlock(s.world, s.pos),
                    cmd::sender::ENTITY => Sender::Entity(s.entity),
                    _ => Sender::Console,
                }
            }

            /// The sender's world, when it has one.
            pub fn world(&self) -> Option<WorldHandle> {
                let w = self.sender_record().world;
                (w.index != WorldHandle::NONE.index).then_some(w)
            }

            /// The sender's position.
            pub fn position(&self) -> Vec3 {
                self.sender_record().pos
            }
        }
    };
}

/// A command being run.
#[derive(Debug)]
pub struct Invocation<'a> {
    raw: &'a cmd::CommandInvocation,
}

impl Args for Invocation<'_> {
    fn raw_args(&self) -> abi::Items<cmd::CommandArg> {
        self.raw.args
    }

    fn raw_sender(&self) -> *const cmd::Sender {
        self.raw.sender
    }
}

args_api!(Invocation);

impl Invocation<'_> {
    /// The command line as typed, without `/`.
    pub fn line(&self) -> &str {
        // SAFETY: the host's string is valid for the call.
        unsafe { str(self.raw.line) }
    }

    /// The player who runs it, or an error for other senders.
    pub fn player(&self) -> Result<crate::Player> {
        match self.sender() {
            Sender::Player(uuid) => Ok(crate::Player::new(uuid)),
            _ => Err(Error::msg("only players can do that")),
        }
    }

    /// Sends a text to the sender: a player gets it, an RCON client in the command's answer,
    /// the console logs it.
    pub fn reply(&self, text: &Text) -> Result<()> {
        if let Sender::Player(uuid) = self.sender() {
            return raw::players::send_message(uuid, text);
        }
        let line = text.plain_text();
        let answer = self.sender_record().answer;
        if answer == 0 || raw::commands::answer(answer, &format!("{line}\n")).is_err() {
            raw::log(abi::log_level::INFO, &line);
        }
        Ok(())
    }
}

/// A request for suggestions.
#[derive(Debug)]
pub struct SuggestRequest<'a> {
    sender: *const cmd::Sender,
    remaining: &'a str,
    args: abi::Items<cmd::CommandArg>,
    rotation: Option<(f32, f32)>,
    /// Where the suggestions begin; `None` on a server without it.
    start: Option<Cell<u32>>,
}

impl Args for SuggestRequest<'_> {
    fn raw_args(&self) -> abi::Items<cmd::CommandArg> {
        self.args
    }

    fn raw_sender(&self) -> *const cmd::Sender {
        self.sender
    }
}

args_api!(SuggestRequest);

impl SuggestRequest<'_> {
    /// What the sender typed for this argument so far.
    pub fn remaining(&self) -> &str {
        self.remaining
    }

    /// The command source's yaw and pitch in degrees, when supplied by the host.
    pub fn rotation(&self) -> Option<(f32, f32)> {
        self.rotation
    }

    /// Lets the suggestions begin `offset` bytes into [`SuggestRequest::remaining`]: they
    /// replace the text from there and leave what is before it, e.g. to complete the last word
    /// of a [`ArgType::GreedyString`]. The latest call counts, for all suggestions of this
    /// answer. When other arguments at the same place have suggestions too, each keeps its own
    /// start.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] for an offset behind the text or inside a character,
    /// [`ErrorCode::Unsupported`] on a server before commands 1.7. The start stays as it was.
    pub fn set_start(&self, offset: usize) -> Result<()> {
        let start = self.start.as_ref().ok_or_else(|| {
            Error::new(
                ErrorCode::Unsupported,
                "this server knows no start of suggestions",
            )
        })?;
        let offset = u32::try_from(offset)
            .ok()
            .filter(|_| self.remaining.is_char_boundary(offset))
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::InvalidArgument,
                    format!("{offset} is not the start of a character in the typed text"),
                )
            })?;
        start.set(offset);
        Ok(())
    }
}

/// Runs a command line as the console.
pub fn run_console(line: &str) -> Result<()> {
    raw::commands::run_console(line)
}

/// A top-level command of the server ([`server_commands`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerCommand {
    /// Its name, e.g. `tp` or `minecraft:version`.
    pub name: String,
    /// The permission node that decides who may use it, if any.
    pub permission: Option<String>,
    /// The operator level it needs when nobody decides the node (0: everyone, 4: owners).
    pub level: u32,
    /// Whether it is another name of a command (`tp` of `teleport`).
    pub alias: bool,
    /// The id of the plugin that added it: `openbukkit` for the commands of Java plugins.
    /// `None` for the server's own ones, and for all on a server before commands 1.11.
    pub owner: Option<String>,
}

/// A command name this plugin asked for and does not have ([`taken_commands`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TakenCommand {
    /// The name the plugin asked for.
    pub name: String,
    /// The id of the plugin that has it (`openbukkit` for a Java plugin's command); `None` for
    /// the server.
    pub owner: Option<String>,
    /// The name the plugin's command has instead, `<plugin id>:<name>`; `None` when nobody can
    /// run it.
    pub given: Option<String>,
}

/// The commands of the server and of all plugins with who added them, by their first word. A
/// command added in this tick is there from the next one on.
///
/// # Errors
/// [`ErrorCode::WrongPhase`](crate::ErrorCode::WrongPhase) in `load`: the server has no commands
/// yet.
pub fn server_commands() -> Result<Vec<ServerCommand>> {
    let mut out = Vec::new();
    let texts = raw::strings(|text| {
        raw::commands::server_commands(&mut |c| {
            let with_owner =
                std::mem::offset_of!(cmd::ServerCommand, owner) + size_of::<abi::Str>();
            let owner = if c.size as usize >= with_owner {
                c.owner
            } else {
                abi::Str::EMPTY
            };
            for s in [c.name, c.permission, owner] {
                // SAFETY: the host's strings are valid during the push.
                text(unsafe { str(s) });
            }
            out.push(ServerCommand {
                name: String::new(),
                permission: None,
                level: c.level,
                alias: c.alias != 0,
                owner: None,
            });
        })
    })?;
    let mut texts = texts.into_iter();
    for command in &mut out {
        command.name = texts.next().unwrap_or_default();
        command.permission = texts.next().filter(|t| !t.is_empty());
        command.owner = texts.next().filter(|t| !t.is_empty());
    }
    Ok(out)
}

/// The names of this plugin's own commands that somebody else has; empty when it got them all.
/// Works everywhere, also in `load`, where it knows the server's commands and those of the
/// plugins loaded before: ask again in `enable` to hear of all.
///
/// # Errors
/// [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported) on a server before commands 1.11.
pub fn taken_commands() -> Result<Vec<TakenCommand>> {
    let texts = raw::strings(|text| {
        raw::commands::taken_commands(&mut |c| {
            for s in [c.name, c.owner, c.given] {
                // SAFETY: the host's strings are valid during the push.
                text(unsafe { str(s) });
            }
        })
    })?;
    let mut texts = texts.into_iter();
    let mut out = Vec::new();
    while let Some(name) = texts.next() {
        out.push(TakenCommand {
            name,
            owner: texts.next().filter(|t| !t.is_empty()),
            given: texts.next().filter(|t| !t.is_empty()),
        });
    }
    Ok(out)
}

/// Sends a player its command tree again (after its permissions changed).
pub fn update(player: Uuid) -> Result<()> {
    raw::commands::update(player)
}

/// Says that this plugin's answers as the permission provider
/// ([`permission_provider`](crate::slots::permission_provider)) may have changed, for one player
/// or (`None`) for everybody, e.g. after a group changed. Call it after the change, from any
/// thread and as often as needed: per tick each player concerned gets one
/// [`PermissionsChanged`](crate::event::PermissionsChanged) with an empty node and its command
/// tree once. Nothing happens for a player who is offline.
///
/// # Errors
/// [`ErrorCode::Denied`](crate::ErrorCode::Denied) when another plugin or none is the permission
/// provider, [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported) on a server before
/// commands 1.12.
pub fn permissions_changed(player: Option<Uuid>) -> Result<()> {
    raw::commands::permissions_changed(player.as_ref(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call of a removed command that comes late does not reach the next one in its slot.
    #[test]
    fn a_slot_used_again_has_other_numbers() {
        let slot = Slot::default();
        assert_eq!(slot.fill(Arc::new("first"), 2), 0);
        assert_eq!(slot.find::<&str>(2), Some((Arc::new("first"), 1)));
        assert_eq!(slot.find::<u8>(2), None, "a tree of another type");
        assert_eq!(slot.find::<&str>(0), None);
        assert!(slot.clear().is_some());
        assert_eq!(slot.find::<&str>(2), None);

        assert_eq!(slot.fill(Arc::new("second"), 3), 2);
        assert_eq!(slot.find::<&str>(1), None);
        assert_eq!(slot.find::<&str>(3), Some((Arc::new("second"), 0)));

        assert_eq!(slot.fill(Arc::new("large"), MAX_NUMBER), 0);
        assert_eq!(slot.fill(Arc::new("next"), 1), 0);
    }
}
