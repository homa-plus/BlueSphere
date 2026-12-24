//! `soulshale.interop`: the host side of [`soulshale_abi::interop`].

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the types of the definition"
)]
use soulshale_abi::interop::*;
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

soulshale_abi::soulshale_interop!(crate::api::generate::host_interface {
    global InteropGlobal, read InteropRead, write InteropWrite, host InteropHost;
});

use crate::api::{HostCall, Result};

impl InteropHost for HostCall<'_> {
    fn offer(&self, spec: &ApiSpec) -> Result<u64> {
        self.inner.offer_api(self.plugin, spec)
    }

    fn withdraw(&self, api: u64) -> Result<()> {
        self.inner.withdraw_api(self.plugin, api)
    }

    fn find(&self, api: &str, major: u32, minor: u32, function: &str) -> Result<u64> {
        self.inner.interop.find(api, major, minor, function)
    }

    fn call(&self, ctx: Ctx, request: &CallRequest) -> Result<Vec<u8>> {
        let (caller, data) = self.caller(request)?;
        // Since 1.1.
        let flags = if (request.size as usize) >= size_of::<CallRequest>() {
            request.flags
        } else {
            0
        };
        self.inner
            .call_api(&caller, ctx, (request.function, flags), data)
    }

    fn call_later(&self, request: &CallRequest, reply: &ReplySpec) -> Result<u64> {
        let (caller, data) = self.caller(request)?;
        self.inner
            .call_api_later(caller, request.function, data, reply)
    }

    fn answer(&self, call: u64, result: i32, data: &[u8]) -> Result<()> {
        self.inner.answer_api(self.plugin, call, result, data)
    }

    fn apis(&self, out: &mut dyn FnMut(&ApiInfo)) -> Result<()> {
        self.inner.interop.list(out);
        Ok(())
    }
}

impl HostCall<'_> {
    /// Who makes a request, and its bytes.
    fn caller<'r>(&self, request: &'r CallRequest) -> Result<(crate::interop::Who, &'r [u8])> {
        if (request.size as usize) < std::mem::offset_of!(CallRequest, flags) {
            return Err(crate::api::Error::invalid(
                "the request record is too small",
            ));
        }
        let caller = self.inner.interop.who(self.plugin, request.identity)?;
        // SAFETY: the bytes of the request are valid for the call.
        Ok((caller, unsafe { request.data.as_slice() }))
    }
}
