//! Texts as JSON (SEC-03), as commands, books and signs hold them, and what the server does with
//! an accepted one: writing it as JSON and NBT and reading that again.

#![no_main]

use libfuzzer_sys::fuzz_target;
use soulshale_protocol::text::Component;

fuzz_target!(|data: &[u8]| {
    soulshale_fuzz::install();
    let Ok(value) = serde_json::from_slice(data) else {
        return;
    };
    let Ok(text) = Component::try_from_json(&value) else {
        return;
    };
    let _ = Component::try_from_json(&text.to_json());
    let _ = Component::try_from_nbt(&text.to_nbt());
});
