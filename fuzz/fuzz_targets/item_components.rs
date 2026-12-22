//! Item stacks from clients with the registries a running server installs (SEC-03, SEC-04), which
//! also check the items inside texts, and what the server does with an accepted value: saving,
//! loading and hashing it.

#![no_main]

use std::sync::Once;

use libfuzzer_sys::fuzz_target;
use soulshale_protocol::codec::Reader;
use soulshale_protocol::components_nbt::{from_nbt, hash, to_nbt};
use soulshale_protocol::item::{InstalledRegistries, ItemStack, RegistryInfo, install_registries};

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut info = RegistryInfo::default();
        let enchantments = vec![
            "minecraft:sharpness".to_owned(),
            "minecraft:mending".to_owned(),
        ];
        info.sizes
            .insert("minecraft:enchantment".to_owned(), enchantments.len());
        info.names
            .insert("minecraft:enchantment".to_owned(), enchantments);
        install_registries(info);
    });
}

fuzz_target!(|data: &[u8]| {
    install();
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
