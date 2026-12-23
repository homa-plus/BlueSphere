//! What the fuzz targets share.

use std::sync::Once;

use soulshale_protocol::item::{RegistryInfo, install_registries};

/// The registries a running server installs: without them item stacks and texts are checked less.
pub fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut info = RegistryInfo::default();
        for (registry, names) in [
            (
                "minecraft:enchantment",
                ["minecraft:sharpness", "minecraft:mending"].as_slice(),
            ),
            ("minecraft:dialog", ["minecraft:server_links"].as_slice()),
        ] {
            let names: Vec<_> = names.iter().map(|&name| name.to_owned()).collect();
            info.sizes.insert(registry.to_owned(), names.len());
            info.names.insert(registry.to_owned(), names);
        }
        info.selector = Some(|pattern| pattern.starts_with('@'));
        install_registries(info);
    });
}
