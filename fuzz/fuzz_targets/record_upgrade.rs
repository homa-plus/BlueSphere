//! Upgrading records of older versions, which plugins read from files players gave them: every
//! kind from every version, through both stages. A record is upgraded or refused, without a panic,
//! a stack overflow or an input that takes long, and what comes out is a record of this version.
//!
//! The first byte is the kind, the next two are the data version, the rest is the record.

#![no_main]

use libfuzzer_sys::fuzz_target;
use soulshale_data::version::DATA_VERSION;
use soulshale_datafix::{RecordError, RecordKind, pre120, upgrade_record};

fuzz_target!(|data: &[u8]| {
    let [kind, high, low, nbt @ ..] = data else {
        return;
    };
    let kind = [
        RecordKind::Entity,
        RecordKind::BlockEntity,
        RecordKind::Item,
    ][usize::from(kind % 3)];
    let versions = DATA_VERSION - pre120::OLDEST + 1;
    let version = pre120::OLDEST + i32::from(u16::from_be_bytes([*high, *low])) % versions;
    if let Ok(record) = upgrade_record(kind, version, nbt) {
        // It may have grown past the limits, but is no malformed record of this version.
        match upgrade_record(kind, DATA_VERSION, &record) {
            Ok(again) => assert_eq!(again, record, "a current record comes back as it is"),
            Err(RecordError::Limit(_)) => {}
            Err(e) => panic!("the upgraded record is refused: {e}"),
        }
    }
});
