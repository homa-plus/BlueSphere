//! Serverbound play packets (SEC-02, SEC-05, SEC-06): every implemented decoder of the state,
//! selected by the packet id at the start of the input, with the registries of a running server.

#![no_main]

use libfuzzer_sys::fuzz_target;
use soulshale_protocol::sets::ServerboundPlay;

fuzz_target!(|data: &[u8]| {
    soulshale_fuzz::install();
    if let Ok(packet) = ServerboundPlay::decode(data) {
        let _ = (packet.cost(), packet.name());
    }
});
