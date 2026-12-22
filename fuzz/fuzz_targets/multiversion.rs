//! Packets of clients of older versions (SEC-02), translated to the server's version, and the
//! server's packets translated for them. The first bytes choose the version, the state and the
//! direction.

#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use soulshale_multiversion::{Accepted, State};

fuzz_target!(|data: &[u8]| {
    static ACCEPTED: OnceLock<Accepted> = OnceLock::new();
    let accepted = ACCEPTED.get_or_init(Accepted::all);
    soulshale_fuzz::install();
    let [version, kind, packets @ ..] = data else {
        return;
    };
    let versions = accepted.versions();
    let protocol = versions[usize::from(*version) % versions.len()].protocol;
    let state = [State::Login, State::Configuration, State::Play][usize::from(kind >> 1) % 3];
    let Some(adapter) = accepted.adapter(protocol, state) else {
        return;
    };
    let (mut serverbound, mut clientbound) = adapter.split();
    // Several packets, each after its length: the translation keeps state between them.
    let mut rest = packets;
    while let [len, tail @ ..] = rest {
        let (packet, next) = tail.split_at(usize::from(*len).min(tail.len()));
        rest = next;
        if kind & 1 == 0 {
            if serverbound.translate(packet).is_err() {
                return;
            }
            while serverbound.pending().is_some() {}
        } else {
            if clientbound.translate(packet).is_err() {
                return;
            }
            while clientbound.pending().is_some() {}
        }
    }
});
