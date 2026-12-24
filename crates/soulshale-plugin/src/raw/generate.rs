//! The generator of the raw layer: `soulshale_abi::soulshale_<area>!` hands each interface's
//! definition to [`sdk_interface!`], which makes one Rust function per C function.
//!
//! Parameter types become Rust types: `Str` a `&str`, `Bytes` a `&[u8]`, `Text` a
//! [`&Text`](crate::Text), `Bool` a `bool`, `In<T>` a `&T`, `Opt<T>` an `Option<&T>`,
//! `InOut<T>` a `&mut T`, `Items<T>` a `&[T]`, `ItemsMut<T>` a `&mut [T]`, `Ctx` a
//! [`&Ctx`](crate::Ctx); every other type stays. The calling plugin's id is filled in. Results:
//! `Str` a `String`, `Bytes` a `Vec<u8>`, `Bool` a `bool`, `Each<T>` a last parameter
//! `out: &mut dyn FnMut(&T)` that receives one element after another, any other `T` itself.
//! `Ptr` a [`RawPtr`](crate::raw::RawPtr). A failed call is an [`Error`](crate::Error) with
//! the host's message.
//!
//! A function is safe only when every one of its parameter types is listed in [`plain_types!`]:
//! types a caller cannot give a wrong pointer. Every other function, so also one with a type that
//! is new in the ABI, is an `unsafe fn` whose documentation names the parameters and what must
//! hold for them. The tests compare the lists with the layouts of the ABI.

/// The Rust type of a parameter type.
macro_rules! sdk_ty {
    (Str) => { &str };
    (Bytes) => { &[u8] };
    (Text) => { &$crate::Text };
    (Bool) => { bool };
    (Ctx) => { &$crate::Ctx<'_> };
    (Ptr) => { $crate::raw::RawPtr };
    (In<$t:ident>) => { &$t };
    (Opt<$t:ident>) => { Option<&$t> };
    (InOut<$t:ident>) => { &mut $t };
    (Items<$t:ident>) => { &[$t] };
    (ItemsMut<$t:ident>) => { &mut [$t] };
    ($t:ident) => { $t };
    ($t:ident<$a:ident>) => { $t<$a> };
}

/// The C value of a Rust parameter.
macro_rules! sdk_conv {
    (Str, $p:ident) => {
        soulshale_abi::Str::new($p)
    };
    (Bytes, $p:ident) => {
        soulshale_abi::Bytes::new($p)
    };
    (Text, $p:ident) => {
        $p.raw()
    };
    (Bool, $p:ident) => {
        soulshale_abi::Bool::from($p)
    };
    (Ctx, $p:ident) => {
        $p.raw()
    };
    (Ptr, $p:ident) => {
        $p.get()
    };
    (In<$t:ident>, $p:ident) => {
        core::ptr::from_ref($p)
    };
    (Opt<$t:ident>, $p:ident) => {
        $p.map_or(core::ptr::null(), core::ptr::from_ref)
    };
    (InOut<$t:ident>, $p:ident) => {
        core::ptr::from_mut($p)
    };
    (Items<$t:ident>, $p:ident) => {
        soulshale_abi::Items::new($p)
    };
    (ItemsMut<$t:ident>, $p:ident) => {
        soulshale_abi::ItemsMut {
            ptr: $p.as_mut_ptr(),
            len: $p.len(),
        }
    };
    ($t:ident, $p:ident) => {
        $p
    };
    ($t:ident<$a:ident>, $p:ident) => {
        $p
    };
}

/// The Rust type of a result type.
macro_rules! sdk_ret {
    (Str) => { String };
    (Bytes) => { Vec<u8> };
    (Bool) => { bool };
    ($t:ident) => { $t };
}

/// Calls with an `out` parameter and reads the result.
macro_rules! sdk_receive {
    (Str, $call:expr) => {
        $crate::raw::read_string($call)
    };
    (Bytes, $call:expr) => {
        $crate::raw::read_bytes($call)
    };
    (Bool, $call:expr) => {
        $crate::raw::read_bool($call)
    };
    ($t:ident, $call:expr) => {
        $crate::raw::read_value::<$t>($call)
    };
}

/// The type an `Each<T>` result hands out: strings are read by the SDK.
macro_rules! sdk_elem {
    (Str) => {
        str
    };
    ($t:ident) => {
        $t
    };
}

/// Calls with a list sink.
macro_rules! sdk_each {
    (Str, $out:ident, $call:expr) => {
        $crate::raw::each_str($out, $call)
    };
    ($t:ident, $out:ident, $call:expr) => {
        $crate::raw::each($out, $call)
    };
}

/// Defines [`sdk_safety!`], which decides whether a function is safe, from the plain types:
///
/// - `values`: parameter types that are safe by themselves: numbers and handles (the host checks
///   them), and those the SDK builds from borrowed Rust values;
/// - `records`: records without pointers that begin with their `size`. The size is checked
///   ([`raw::covered`](crate::raw::covered)): a server with a longer record would read past a
///   record that claims to be longer than it is;
/// - `others`: borrowed types without pointers and without a `size` to check.
macro_rules! plain_types {
    (
        [$d:tt]
        values { $( $value:ident )* }
        records { $( $rwrap:ident $rmod:ident::$record:ident, )* }
        others { $( $owrap:ident $other:ident, )* }
    ) => {
        /// Sorts the parameters of a function and hands it to [`sdk_function!`] with the records
        /// to check, or with `unsafe` and its conditions.
        macro_rules! sdk_safety {
            // Every parameter is plain.
            ($d args:tt [$d($d check:ident)*] []) => {
                $crate::raw::generate::sdk_function! { [] [] [$d($d check)*] $d args }
            };
            // The conditions of the others.
            ($d args:tt [$d($d check:ident)*] [$d($d p:ident $d t:ident)+]) => {
                $crate::raw::generate::sdk_function! {
                    [
                        ///
                        /// # Safety
                        ///
                        $d(
                            #[doc = concat!(
                                "- `", stringify!($d p), "` ([`", stringify!($d t), "`]): ",
                                $crate::raw::generate::sdk_condition!($d t)
                            )]
                        )+
                    ]
                    [unsafe] [] $d args
                }
            };
            $(
                ($d args:tt $d checks:tt $d unsafe_:tt $d p:ident : $value $d(, $d($d rest:tt)*)?) => {
                    $crate::raw::generate::sdk_safety! { $d args $d checks $d unsafe_ $d($d($d rest)*)? }
                };
            )*
            $(
                ($d args:tt [$d($d check:ident)*] $d unsafe_:tt $d p:ident : $rwrap<$record> $d(, $d($d rest:tt)*)?) => {
                    $crate::raw::generate::sdk_safety! { $d args [$d($d check)* $d p] $d unsafe_ $d($d($d rest)*)? }
                };
            )*
            $(
                ($d args:tt $d checks:tt $d unsafe_:tt $d p:ident : $owrap<$other> $d(, $d($d rest:tt)*)?) => {
                    $crate::raw::generate::sdk_safety! { $d args $d checks $d unsafe_ $d($d($d rest)*)? }
                };
            )*
            ($d args:tt $d checks:tt [$d($d unsafe_:tt)*] $d p:ident : $d wrap:ident<$d t:ident> $d(, $d($d rest:tt)*)?) => {
                $crate::raw::generate::sdk_safety! { $d args $d checks [$d($d unsafe_)* $d p $d t] $d($d($d rest)*)? }
            };
            ($d args:tt $d checks:tt [$d($d unsafe_:tt)*] $d p:ident : $d t:ident $d(, $d($d rest:tt)*)?) => {
                $crate::raw::generate::sdk_safety! { $d args $d checks [$d($d unsafe_)* $d p $d t] $d($d($d rest)*)? }
            };
        }

        $(
            impl $crate::raw::Record for soulshale_abi::$rmod::$record {
                fn size(&self) -> u32 {
                    self.size
                }
            }
        )*

        /// The parameter types that keep a function safe, as the ABI writes them.
        #[cfg(test)]
        pub(super) const PLAIN: &[&str] = &[
            $( stringify!($value), )*
            $( concat!(stringify!($rwrap), "<", stringify!($record), ">"), )*
            $( concat!(stringify!($owrap), "<", stringify!($other), ">"), )*
        ];

        /// The records whose `size` is checked.
        #[cfg(test)]
        pub(super) const CHECKED: &[&str] = &[$( stringify!($record), )*];
    };
}

plain_types! {
    [$]
    values {
        Aabb BlockBox BlockPos BlockState Bool Bytes Ctx ItemStack Key PluginId Ptr Str Text Uuid
        Vec3 WorldHandle f32 f64 i32 i64 u32 u64
    }
    records {
        In bossbars::BossBarState,
        In bossbars::EntityBarState,
        In client::AnimationSpec,
        In client::LevelEventSpec,
        In client::LookSpec,
        In client::ShownEffect,
        Opt client::ClientBorder,
        In commands::Sender,
        In entities::DamageSpec,
        In entities::EffectSpec,
        In inventories::AnvilState,
        In inventories::Holder,
        In loot::LootParams,
        In maps::MapInfo,
        In menu_targets::MenuTarget,
        In services::ProtectionAreaQuery,
        In services::ProtectionQuery,
        In structures::PlaceSpec,
        In worlds::BorderInfo,
        In worlds::Broadcast,
        In worlds::ClockInfo,
        In worlds::ExplosionSpec,
        In worlds::MoveQuery,
        In worlds::RaySpec,
    }
    others {
        In Location,
        Items BlockChange,
        Items BlockPos,
        Items BlockState,
        Items EquipmentItem,
        Items ItemStack,
        Items MerchantOffer,
        Items SlotContent,
        Items Uuid,
        Items i64,
        Items u32,
        Items u64,
        ItemsMut BlockState,
        ItemsMut EntityInfo,
        ItemsMut ItemStack,
        ItemsMut SlotContent,
        ItemsMut i32,
        ItemsMut u32,
        ItemsMut u64,
        ItemsMut u8,
        Opt Uuid,
        // The host only overwrites these: it never reads the values that are there.
        ItemsMut Value,
    }
}

/// Defines [`sdk_condition!`]: what must hold for a parameter that is not plain. `kept` are the
/// types with functions the host calls.
macro_rules! conditions {
    ([$d:tt] kept { $( $kept:ident )* }) => {
        /// The condition of a parameter type, as a string literal.
        macro_rules! sdk_condition {
            $( ($kept) => { $crate::raw::generate::kept_condition!() }; )*
            (HostedLock) => {
                "its context is the one of the running callback, `holder` and `user` are valid and \
                 its functions may be called with `user` on this thread until the call returns."
            };
            (GenChunk) => {
                "the record the host passed to the generator or populator that is running, \
                 unchanged."
            };
            (ChunkData) => {
                "every pointer in it and in its sections is null with the length 0 or points to as \
                 many initialised elements as its length says; the memory stays valid during the \
                 call and nothing else uses what the call writes to. Every `size` is at most the \
                 size of its record."
            };
            ($d t:ident) => {
                "every pointer in it, also in the records it points to, is null with the length 0 \
                 or points to as many initialised elements as its length says, which stay valid and \
                 unchanged during the call. Every `size` is at most the size of its record."
            };
        }

        /// The types of [`kept_condition!`].
        #[cfg(test)]
        pub(super) const KEPT: &[&str] = &[$( stringify!($kept), )*];
    };
}

/// The condition of a type with functions the host keeps.
macro_rules! kept_condition {
    () => {
        "its functions do what their types document, on every thread the host may call them from; \
         they and what is passed to them as `user` stay valid until its `drop` ran, or as long as \
         the process when it has none. Every other pointer in it, also in the records it points to, \
         is null with the length 0 or points to as many initialised elements as its length says, \
         which stay valid and unchanged during the call. Every `size` is at most the size of its \
         record."
    };
}

conditions! {
    [$]
    kept {
        ApiSpec AudioSpec ChunkRequestSpec ClickCallbackSpec CommandSpec ContextGoalSpec
        DensityFunctionSpec EconomySpec GeneratorSpec GoalSpec GroupsListener GroupsSpec HangReport
        HttpSpec PacketSpec PermissionFn PermissionWithLocationFn PlaceholderSpec PlayerDataSpec
        PopulatorSpec ProtectionAreaSpec ProtectionSpec RegistryModifierSpec ReplySpec
        StructureTransformer SubscribeSpec TaskSpec TransactionSpec
    }
}

/// Generates the raw functions of an interface (see the module documentation).
macro_rules! sdk_interface {
    (
        $field:ident;
        interface $table:ident {
            $(
                $(#[doc = $fdoc:literal])*
                fn $fname:ident ( $first:ident : $fty:ident $(, $p:ident : $pt:ident $(< $pa:ident >)? )* )
                    $( -> $rty:ident $(< $rarg:ident >)? )?
                    [ $($owner:tt)* ];
            )*
        }
    ) => {
        $(
            $crate::raw::generate::sdk_safety! {
                {$field [$(#[doc = $fdoc])*] $fname $first ( $( $p : $pt $(< $pa >)? ),* ) [$( $rty $(< $rarg >)? )?]}
                [] [] $( $p : $pt $(< $pa >)? ),*
            }
        )*
    };
}

/// One raw function: its conditions and `unsafe` if it is not safe, the records to check, and
/// the function.
macro_rules! sdk_function {
    // The calling plugin as first parameter.
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident plugin ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) []}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f($($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)*) -> $crate::Result<()> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::error::check(unsafe { (table.$f)(host.id, $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)*) })
        }
    };
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident plugin ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) [Each<$et:ident>]}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f($($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)* out: &mut dyn FnMut(&$crate::raw::generate::sdk_elem!($et))) -> $crate::Result<()> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::raw::generate::sdk_each!($et, out, |sink| unsafe { (table.$f)(host.id, $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)* sink) })
        }
    };
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident plugin ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) [$rt:ident]}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f($($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)*) -> $crate::Result<$crate::raw::generate::sdk_ret!($rt)> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::raw::generate::sdk_receive!($rt, |out| unsafe { (table.$f)(host.id, $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)* out) })
        }
    };
    // The callback's context as first parameter.
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident ctx ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) []}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f(ctx: &$crate::Ctx<'_>, $($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)*) -> $crate::Result<()> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::error::check(unsafe { (table.$f)(ctx.raw(), $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)*) })
        }
    };
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident ctx ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) [Each<$et:ident>]}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f(ctx: &$crate::Ctx<'_>, $($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)* out: &mut dyn FnMut(&$crate::raw::generate::sdk_elem!($et))) -> $crate::Result<()> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::raw::generate::sdk_each!($et, out, |sink| unsafe { (table.$f)(ctx.raw(), $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)* sink) })
        }
    };
    ([$($c:tt)*] [$($u:tt)*] [$($check:ident)*] {$field:ident [$($m:tt)*] $f:ident ctx ( $($p:ident : $pt:ident $(< $pa:ident >)?),* ) [$rt:ident]}) => {
        $($m)*
        $($c)*
        #[allow(clippy::too_many_arguments, reason = "the C signature of the definition")]
        pub $($u)* fn $f(ctx: &$crate::Ctx<'_>, $($p: $crate::raw::generate::sdk_ty!($pt $(< $pa >)?),)*) -> $crate::Result<$crate::raw::generate::sdk_ret!($rt)> {
            $($crate::raw::covered($check)?;)*
            let host = $crate::raw::host()?;
            let table = $crate::raw::Table::get(host.tables.$field)?;
            // SAFETY: the table is the host's; every argument is valid for the call, which the
            // caller of an unsafe function promised.
            $crate::raw::generate::sdk_receive!($rt, |out| unsafe { (table.$f)(ctx.raw(), $($crate::raw::generate::sdk_conv!($pt $(< $pa >)?, $p),)* out) })
        }
    };
}

pub(crate) use {
    kept_condition, sdk_condition, sdk_conv, sdk_each, sdk_elem, sdk_function, sdk_interface,
    sdk_receive, sdk_ret, sdk_safety, sdk_ty,
};
