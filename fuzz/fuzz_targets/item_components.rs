//! Item stacks from clients with the registries a running server installs (SEC-03, SEC-04), which
//! also check the items inside texts, and what the server does with an accepted value: saving,
//! loading and hashing it.

#![no_main]

use libfuzzer_sys::fuzz_target;
use soulshale_protocol::codec::Reader;
use soulshale_protocol::components_nbt::{from_nbt, hash, to_nbt};
use soulshale_protocol::item::{InstalledRegistries, ItemStack};

fuzz_target!(|data: &[u8]| {
    soulshale_fuzz::install();
    let names = InstalledRegistries;
    let Ok(stack) = ItemStack::decode_untrusted(&mut Reader::new(data), &names) else {
        return;
    };
    for (id, value) in stack.patch().into_iter().flat_map(|p| &p.added) {
        let _ = hash(*id, value, &names);
        if let Ok(tag) = to_nbt(*id, value, &names) {
            let _ = from_nbt(*id, &tag, &names);
        }
    }
});
