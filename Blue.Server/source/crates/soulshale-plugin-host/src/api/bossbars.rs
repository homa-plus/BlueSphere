//! `soulshale.bossbars`: the host side of [`soulshale_abi::bossbars`].

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the definition's types"
)]
use soulshale_abi::bossbars::*;
#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the definition's types"
)]
use soulshale_abi::{
    Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut, ItemStack,
    Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid, Value, Vec3,
    WorldHandle,
};

soulshale_abi::soulshale_bossbars!(crate::api::generate::host_interface {
    global BossBarsGlobal, read BossBarsRead, write BossBarsWrite, host BossBarsHost;
});
