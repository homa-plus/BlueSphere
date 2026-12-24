//! `soulshale.services`: standard contracts plugins offer each other: placeholders, an economy,
//! groups with their meta, and protection. A provider registers a record of functions with a
//! [`service_priority`]; a consumer calls the host, which asks the provider of the highest
//! priority (of equal priorities the later registration), as Bukkit's services manager orders
//! them. A provider registered in `load` answers from then on, also before its plugin's
//! `enable`; a plugin's providers and listeners go away when it is disabled.
//!
//! The contracts are passive: nothing runs until a consumer calls, and nothing holds a server
//! awake. Providers answer from their own data: every provider function may be called from any
//! thread, also from several at once, and reads no world. A provider that is slow to answer
//! slows the caller (a tick, when a handler asks): answer from memory.

use super::prelude::*;

decl! {
    types {
        /// Writes the value of a placeholder of the provider's namespace to `out`: `params` is
        /// what follows `<namespace>_` (`%<namespace>_<params>%`, empty for `%<namespace>%`),
        /// `player` the player it is resolved for, null without one.
        /// [`status::NOT_FOUND`]: no such placeholder (the text stays as it is).
        pub type PlaceholderFn = unsafe extern "C" fn(
            user: *mut c_void,
            player: *const Uuid,
            params: Str,
            out: *const ByteSink,
        ) -> Status;
        /// Writes whether `account` has an account to `out`.
        pub type EconomyHasFn =
            unsafe extern "C" fn(user: *mut c_void, account: Uuid, out: *mut Bool) -> Status;
        /// Creates the account of `account`; [`status::OK`] also when it exists.
        pub type EconomyCreateFn = unsafe extern "C" fn(user: *mut c_void, account: Uuid) -> Status;
        /// Writes the balance of `account` in `currency` (empty: the default currency) to
        /// `out`; [`status::NOT_FOUND`] without an account.
        pub type EconomyBalanceFn = unsafe extern "C" fn(
            user: *mut c_void,
            account: Uuid,
            currency: Str,
            out: *mut f64,
        ) -> Status;
        /// Changes balances (`kind`, one of [`economy_change`]; `other` receives a transfer)
        /// and writes the outcome to `result`. [`status::OK`] also for a refused change (its
        /// [`EconomyResult::reason`] says why); [`status::UNSUPPORTED`] for a kind the provider
        /// does not offer.
        pub type EconomyChangeFn = unsafe extern "C" fn(
            user: *mut c_void,
            kind: u32,
            account: Uuid,
            other: Uuid,
            currency: Str,
            amount: f64,
            result: *mut EconomyResult,
        ) -> Status;
        /// Writes a text (`kind`, one of [`economy_text`]) to `out`: `amount` is read by
        /// [`economy_text::FORMAT`], `currency` (empty: the default) by every kind but
        /// [`economy_text::NAME`].
        pub type EconomyTextFn = unsafe extern "C" fn(
            user: *mut c_void,
            kind: u32,
            currency: Str,
            amount: f64,
            out: *const ByteSink,
        ) -> Status;
        /// Pushes the groups of `player` to `out`, its primary group first; with a null
        /// `player` every group. `world` names the world they apply in, empty: everywhere.
        pub type GroupsListFn = unsafe extern "C" fn(
            user: *mut c_void,
            player: *const Uuid,
            world: Str,
            out: *const ListSink<Str>,
        ) -> Status;
        /// Writes a value (`kind`, one of [`group_value`]; `key` names a meta value) of
        /// `player`, or with a null `player` of the group `group`, to `out`.
        /// [`status::NOT_FOUND`]: it has none.
        pub type GroupsValueFn = unsafe extern "C" fn(
            user: *mut c_void,
            player: *const Uuid,
            group: Str,
            world: Str,
            kind: u32,
            key: Str,
            out: *const ByteSink,
        ) -> Status;
        /// The groups or meta of `player` changed; with a null `player` those of the group
        /// `group`, with an empty `group` too: of anyone.
        pub type GroupsChangedFn =
            unsafe extern "C" fn(user: *mut c_void, player: *const Uuid, group: Str);
        /// Answers a protection query: writes one of [`protection_answer`] to `out`.
        pub type ProtectionFn = unsafe extern "C" fn(
            user: *mut c_void,
            query: *const ProtectionQuery,
            out: *mut u32,
        ) -> Status;
        /// Since 1.2. Answers a protection query about a box: fills `answer`, whose `answer`
        /// is [`protection_answer::ABSTAIN`] and whose masks are all 0 at the start.
        pub type ProtectionAreaFn = unsafe extern "C" fn(
            user: *mut c_void,
            query: *const ProtectionAreaQuery,
            answer: *mut ProtectionAreaAnswer,
        ) -> Status;
    }
    consts {
        /// The order of providers of a contract, as Bukkit's `ServicePriority`: the highest
        /// answers.
        pub mod service_priority: u32 {
            /// Asked last.
            LOWEST = 0,
            /// Below normal.
            LOW = 1,
            /// The usual priority.
            NORMAL = 2,
            /// Above normal.
            HIGH = 3,
            /// Asked first.
            HIGHEST = 4,
        }
        /// The contracts ([`ServiceProvider::contract`]).
        pub mod contract: u32 {
            /// Placeholders in texts.
            PLACEHOLDERS = 1,
            /// An economy.
            ECONOMY = 2,
            /// Groups and their meta.
            GROUPS = 3,
            /// Protection of places.
            PROTECTION = 4,
            /// Audio for the players of a voice chat (`soulshale.audio`; since 1.1).
            AUDIO = 5,
        }
        /// Flags of `placeholder_resolve`.
        pub mod placeholder_flag: u32 {
            /// Placeholders in braces, `{<namespace>_<params>}`, instead of percent signs.
            BRACKETS = 1,
        }
        /// Balance changes.
        pub mod economy_change: u32 {
            /// Adds `amount` to `account`.
            DEPOSIT = 1,
            /// Takes `amount` from `account`.
            WITHDRAW = 2,
            /// Moves `amount` from `account` to `other`.
            TRANSFER = 3,
        }
        /// Why a balance change was refused ([`EconomyResult::reason`]).
        pub mod economy_reason: u32 {
            /// Done.
            SUCCESS = 0,
            /// The account has too little.
            INSUFFICIENT_FUNDS = 1,
            /// An account does not exist.
            NO_ACCOUNT = 2,
            /// The amount is negative or not a number.
            INVALID_AMOUNT = 3,
            /// A balance would pass the economy's limit.
            LIMIT = 4,
            /// Refused for another reason.
            FAILED = 5,
        }
        /// Texts of an economy.
        pub mod economy_text: u32 {
            /// The economy's name.
            NAME = 1,
            /// The name of one unit of the currency.
            CURRENCY_SINGULAR = 2,
            /// The name of several units of the currency.
            CURRENCY_PLURAL = 3,
            /// `amount` formatted for players, e.g. `$1,250.00`.
            FORMAT = 4,
        }
        /// Values of a player or group.
        pub mod group_value: u32 {
            /// The player's primary group.
            PRIMARY_GROUP = 1,
            /// The chat prefix.
            PREFIX = 2,
            /// The chat suffix.
            SUFFIX = 3,
            /// The meta value named `key`.
            META = 4,
        }
        /// What a protection query asks about ([`ProtectionQuery::action`]).
        pub mod protection_action: u32 {
            /// Placing a block at the position.
            PLACE = 1,
            /// Breaking the block at the position.
            BREAK = 2,
            /// Using the block at the position (doors, buttons, containers).
            INTERACT = 3,
            /// Damaging `target`, which stands at the position.
            DAMAGE = 4,
            /// Entering the position.
            ENTER = 5,
            /// Since 1.2. Changing the blocks of an area: breaking what is there and placing
            /// something else. Only for `may_area`: `may` refuses it, and providers are asked
            /// for `BREAK` and `PLACE`.
            EDIT = 6,
        }
        /// A protection provider's answer.
        pub mod protection_answer: u32 {
            /// The provider does not decide; the next provider is asked.
            ABSTAIN = 0,
            /// Allowed.
            ALLOW = 1,
            /// Denied.
            DENY = 2,
            /// Since 1.2. Only for areas: not the same for every block, or not known without
            /// the masks.
            MIXED = 3,
        }
        /// Since 1.2. Limits of `may_area`.
        pub mod protection_limits: u32 {
            /// The most blocks of an area asked with a mask: a chunk column 512 blocks high.
            MAX_MASK_VOLUME = 131_072,
            /// The most blocks of an area for which providers without area answers are asked
            /// block by block when there is no mask; above, such a provider makes the answer
            /// [`protection_answer::MIXED`].
            MAX_CHECKED_VOLUME = 4096,
        }
    }
    structs {
        /// A placeholder namespace.
        pub struct PlaceholderSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`service_priority`].
            pub priority: u32,
            /// The namespace: 1 to 64 bytes of ASCII letters, digits, `-` and `.`, compared
            /// without case (`%<namespace>_<params>%`).
            pub namespace: Str,
            /// Passed to `resolve`.
            pub user: *mut c_void,
            /// Frees `user` when the namespace goes away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Resolves a placeholder.
            pub resolve: PlaceholderFn,
        }
        /// An economy provider.
        pub struct EconomySpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`service_priority`].
            pub priority: u32,
            /// Digits after the decimal point amounts have; -1: any.
            pub fractional_digits: i32,
            /// Passed to every function.
            pub user: *mut c_void,
            /// Frees `user` when the provider goes away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Whether an account exists.
            pub has_account: EconomyHasFn,
            /// Creates an account.
            pub create_account: EconomyCreateFn,
            /// A balance.
            pub balance: EconomyBalanceFn,
            /// Changes balances.
            pub change: EconomyChangeFn,
            /// The economy's texts.
            pub text: EconomyTextFn,
        }
        /// The outcome of a balance change.
        pub struct EconomyResult {
            /// Size of this record in bytes (set by the host).
            pub size: u32,
            /// One of [`economy_reason`].
            pub reason: u32,
            /// The balance of `account` afterwards; NaN when unknown.
            pub balance: f64,
        }
        /// A groups provider: groups, prefixes, suffixes and meta values of players and groups.
        /// It adds to the permission provider of `soulshale.slots`, which still answers
        /// permission checks.
        pub struct GroupsSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`service_priority`].
            pub priority: u32,
            /// Passed to every function.
            pub user: *mut c_void,
            /// Frees `user` when the provider goes away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Lists groups.
            pub list: GroupsListFn,
            /// A value.
            pub value: GroupsValueFn,
        }
        /// A listener for changes of groups and meta (`groups_changed`).
        pub struct GroupsListener {
            /// Size of this record in bytes.
            pub size: u32,
            /// Passed to `changed`.
            pub user: *mut c_void,
            /// Frees `user` when the listener goes away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Called on the thread that reports the change.
            pub changed: GroupsChangedFn,
        }
        /// A protection query.
        pub struct ProtectionQuery {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`protection_action`].
            pub action: u32,
            /// The player who acts; all zero for none (a machine, an explosion).
            pub player: Uuid,
            /// The world.
            pub world: WorldHandle,
            /// The block position.
            pub pos: BlockPos,
            /// The entity a [`protection_action::DAMAGE`] hits; all zero otherwise.
            pub target: Uuid,
        }
        /// A protection provider.
        pub struct ProtectionSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`service_priority`].
            pub priority: u32,
            /// Passed to `check`.
            pub user: *mut c_void,
            /// Frees `user` when the provider goes away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Answers a query.
            pub check: ProtectionFn,
        }
        /// Since 1.2. A protection query about a box (`may_area`).
        pub struct ProtectionAreaQuery {
            /// Size of this record in bytes.
            pub size: u32,
            /// [`protection_action::PLACE`], [`protection_action::BREAK`] or, only from
            /// callers of `may_area`, [`protection_action::EDIT`].
            pub action: u32,
            /// The player who acts; all zero for none.
            pub player: Uuid,
            /// The world.
            pub world: WorldHandle,
            /// The box, both corners inclusive.
            pub area: BlockBox,
        }
        /// Since 1.2. A provider's answer about a box.
        pub struct ProtectionAreaAnswer {
            /// Size of this record in bytes.
            pub size: u32,
            /// Out: one of [`protection_answer`] for the whole box.
            pub answer: u32,
            /// Out, read for [`protection_answer::MIXED`]: the blocks the provider allows, one
            /// bit per block, lowest bit of the first word first, in the order of block arrays
            /// over a [`BlockBox`]: block `((y - min.y) * size_z + (z - min.z)) * size_x +
            /// (x - min.x)`. A block with neither its bit here nor in `deny` is one the
            /// provider abstains for; one with both is denied. Empty when the caller wants no
            /// mask.
            pub allow: ItemsMut<u64>,
            /// Out: the blocks the provider denies, like `allow` and as long.
            pub deny: ItemsMut<u64>,
        }
        /// Since 1.2. Area answers of a plugin that is a protection provider
        /// (`protection_area_register`).
        pub struct ProtectionAreaSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Passed to `check`.
            pub user: *mut c_void,
            /// Frees `user` when the area answers go away; null: nothing to free.
            pub drop: Option<DropFn>,
            /// Answers a query about a box.
            pub check: ProtectionAreaFn,
        }
        /// A registered provider (`providers`).
        pub struct ServiceProvider {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`contract`].
            pub contract: u32,
            /// One of [`service_priority`].
            pub priority: u32,
            /// The id of the plugin that provides it.
            pub plugin: Str,
            /// The namespace of a placeholder provider; empty for the other contracts.
            pub name: Str,
        }
    }
}

output_by_pointer!(EconomyResult);

interface! {
    /// Standard contracts between plugins: placeholders, economy, groups, protection.
    pub interface Services = "soulshale.services" (1, 2), export soulshale_services {
        /// Registers a placeholder namespace; replaces the plugin's earlier provider of it.
        fn placeholder_register(plugin: PluginId, spec: In<PlaceholderSpec>) [host];
        /// Removes the plugin's provider of a namespace.
        fn placeholder_unregister(plugin: PluginId, namespace: Str) [host];
        /// Replaces the placeholders in `text` (`%<namespace>_<params>%`, with
        /// [`placeholder_flag::BRACKETS`] `{<namespace>_<params>}`) for `player` (null: none).
        /// Placeholders nobody resolves stay as they are.
        fn placeholder_resolve(plugin: PluginId, player: Opt<Uuid>, text: Str, flags: u32) -> Str [host];
        /// The value of one placeholder; [`status::NOT_FOUND`] when nobody resolves it.
        fn placeholder_value(plugin: PluginId, namespace: Str, params: Str, player: Opt<Uuid>) -> Str [host];
        /// Becomes an economy provider; replaces the plugin's earlier one.
        fn economy_register(plugin: PluginId, spec: In<EconomySpec>) [host];
        /// Removes the plugin's economy provider.
        fn economy_unregister(plugin: PluginId) [host];
        /// Whether `account` has an account. [`status::NOT_FOUND`] for every economy call
        /// without a provider.
        fn economy_has_account(plugin: PluginId, account: Uuid) -> Bool [host];
        /// Creates the account of `account`.
        fn economy_create_account(plugin: PluginId, account: Uuid) [host];
        /// The balance of `account` in `currency` (empty: the default currency).
        fn economy_balance(plugin: PluginId, account: Uuid, currency: Str) -> f64 [host];
        /// Changes balances (one of [`economy_change`]; `other` receives a transfer). A
        /// negative or non-finite amount is refused with [`economy_reason::INVALID_AMOUNT`].
        /// A provider without its own transfer gets a withdrawal and a deposit; when the
        /// deposit fails, the withdrawal is paid back.
        fn economy_change(plugin: PluginId, kind: u32, account: Uuid, other: Uuid, currency: Str, amount: f64) -> EconomyResult [host];
        /// A text of the economy (one of [`economy_text`]).
        fn economy_text(plugin: PluginId, kind: u32, currency: Str, amount: f64) -> Str [host];
        /// Digits after the decimal point amounts have; -1: any.
        fn economy_digits(plugin: PluginId) -> i32 [host];
        /// Becomes a groups provider; replaces the plugin's earlier one.
        fn groups_register(plugin: PluginId, spec: In<GroupsSpec>) [host];
        /// Removes the plugin's groups provider.
        fn groups_unregister(plugin: PluginId) [host];
        /// The groups of `player` (primary first), with null every group, in `world` (empty:
        /// everywhere). [`status::NOT_FOUND`] for every groups call without a provider.
        fn groups_list(plugin: PluginId, player: Opt<Uuid>, world: Str) -> Each<Str> [host];
        /// A value (one of [`group_value`]) of `player`, with null of the group `group`.
        fn groups_value(plugin: PluginId, player: Opt<Uuid>, group: Str, world: Str, kind: u32, key: Str) -> Str [host];
        /// Adds a listener for changes of groups and meta.
        fn groups_listen(plugin: PluginId, listener: In<GroupsListener>) [host];
        /// Tells the listeners that the groups or meta of `player` (null: of the group
        /// `group`; empty too: of anyone) changed, on this thread. Only for a plugin with a
        /// groups provider ([`status::DENIED`] otherwise).
        fn groups_changed(plugin: PluginId, player: Opt<Uuid>, group: Str) [host];
        /// Becomes a protection provider; replaces the plugin's earlier one.
        fn protection_register(plugin: PluginId, spec: In<ProtectionSpec>) [host];
        /// Removes the plugin's protection provider.
        fn protection_unregister(plugin: PluginId) [host];
        /// Whether the query's action is allowed: the providers are asked by priority until one
        /// allows or denies; allowed when none decides (also without providers). A provider
        /// that fails denies.
        fn may(plugin: PluginId, query: In<ProtectionQuery>) -> Bool [host];
        /// The providers of a contract (one of [`contract`]), the one that answers first.
        fn providers(plugin: PluginId, contract: u32) -> Each<ServiceProvider> [host];
        /// Since 1.2. Adds answers for whole boxes to the plugin's protection provider;
        /// replaces its earlier ones. `may_area` then asks them instead of the provider's
        /// per-block check, at the provider's priority, for [`protection_action::PLACE`] and
        /// [`protection_action::BREAK`], from any thread and several at once. They may be
        /// stricter than the per-block check (see `may_area`), never more lenient: they deny
        /// every block it denies and allow only blocks it allows. They go away with the
        /// provider, also when `protection_register` replaces it. [`status::DENIED`] without a
        /// provider of the plugin.
        fn protection_area_register(plugin: PluginId, spec: In<ProtectionAreaSpec>) [host];
        /// Since 1.2. Whether the query's action is allowed in the whole box
        /// ([`protection_answer::ALLOW`]), nowhere in it ([`protection_answer::DENY`]) or in
        /// parts ([`protection_answer::MIXED`], without a mask also when it is not known).
        /// Per block the providers are asked by the rule of `may`; [`protection_action::EDIT`] is
        /// allowed where both `BREAK` and `PLACE` are. A question like `may`: nothing is
        /// enforced.
        ///
        /// The question comes from tools that change many blocks at once for a player (a world
        /// editor), and a provider may be stricter here than in `may`: it can let a player
        /// build by hand and still refuse editing tools.
        ///
        /// `denied` is empty, or a mask of one bit per block (rounded up to whole words) that
        /// gets the denied blocks, ordered like [`ProtectionAreaAnswer::allow`]:
        /// [`status::LIMIT`] over more than [`protection_limits::MAX_MASK_VOLUME`] blocks,
        /// [`status::INVALID_ARGUMENT`] for another length, and for a box whose corners are
        /// not in order.
        ///
        /// A provider that fails or gives an unknown answer denies the blocks no provider
        /// before it decided. One without area answers is asked per block: with a mask up to
        /// `MAX_MASK_VOLUME` times per action (262,144 calls for `EDIT`), without one up to
        /// [`protection_limits::MAX_CHECKED_VOLUME`] times. So ask for masks from a background
        /// thread, never on a tick.
        fn may_area(plugin: PluginId, query: In<ProtectionAreaQuery>, denied: ItemsMut<u64>) -> u32 [host];
    }
}

unit!(Services);
