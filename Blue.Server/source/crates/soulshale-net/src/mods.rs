//! The mods a client says it has (`minecraft:mod_list`, Vanilla's `ModListPayload` and
//! `ClientDebugInfo.appendModInfo`): modded clients send names and properties of their mods, a
//! Vanilla client an empty list.

use soulshale_protocol::codec::Reader;
#[cfg(any(target_os = "linux", test))]
use soulshale_protocol::codec::{write_len, write_str};
use soulshale_protocol::types::Identifier;
use soulshale_protocol::{Error, Result};
use std::collections::BTreeMap;

/// Vanilla's limits of one payload.
const MAX_MODS: usize = 8192;
const MAX_MOD_NAME: usize = 256;
const MAX_PROPERTIES: usize = 32;
const MAX_PROPERTY_NAME: usize = 64;
const MAX_VALUE: usize = 128;
/// Vanilla's limits of everything a client sent: properties, and characters of their names and
/// values.
const MAX_STORED: usize = 16_384;
const QUOTA: usize = 8 << 20;

/// The properties of a mod by name.
type Properties = BTreeMap<String, String>;

/// What a client told about its mods: their properties by the mods' names, all of them
/// `namespace:path`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientMods {
    mods: BTreeMap<String, Properties>,
    properties: usize,
    /// Characters stored, against [`QUOTA`].
    used: usize,
}

impl ClientMods {
    /// The mods with their properties, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &BTreeMap<String, String>)> {
        self.mods.iter().map(|(name, p)| (name.as_str(), p))
    }

    /// Adds a payload to what the client sent before. An error (Vanilla disconnects) for a
    /// payload that does not decode, too many mods or properties, and a property sent twice.
    pub(crate) fn append(&mut self, payload: &[u8]) -> Result<()> {
        let mut r = Reader::new(payload);
        let sent = read(&mut r, MAX_MODS)?;
        if !r.rest().is_empty() {
            return Err(Error::Invalid("bytes after the mod list"));
        }
        self.add(sent)
    }

    fn add(&mut self, sent: BTreeMap<String, Properties>) -> Result<()> {
        for (name, properties) in sent {
            if properties.is_empty() {
                self.charge(name.len())?;
            }
            for (key, value) in &properties {
                if self.properties >= MAX_STORED {
                    return Err(Error::Invalid("too many mod properties"));
                }
                self.properties = self.properties.saturating_add(1);
                self.charge(
                    name.len()
                        .saturating_add(key.len())
                        .saturating_add(value.encode_utf16().count()),
                )?;
            }
            let known = self.mods.entry(name).or_default();
            for (key, value) in properties {
                if known.insert(key, value).is_some() {
                    return Err(Error::Invalid("a mod property sent twice"));
                }
            }
        }
        Ok(())
    }

    fn charge(&mut self, characters: usize) -> Result<()> {
        self.used = self.used.saturating_add(characters);
        if self.used > QUOTA {
            return Err(Error::Invalid("mod properties too long"));
        }
        Ok(())
    }

    /// The list in the payload's form, for the handover to a new process (Linux only).
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        write_len(&mut out, self.mods.len());
        for (name, properties) in &self.mods {
            write_str(&mut out, name);
            write_len(&mut out, properties.len());
            for (key, value) in properties {
                write_str(&mut out, key);
                write_str(&mut out, value);
            }
        }
        out
    }

    /// Reads [`Self::encode`]'s list, which several payloads may have filled.
    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn decode(data: &[u8]) -> Result<Self> {
        let mut mods = Self::default();
        mods.add(read(&mut Reader::new(data), usize::MAX)?)?;
        Ok(mods)
    }
}

/// A map of mods to maps of properties; of a name sent twice the last one counts, as in the
/// maps Vanilla reads.
fn read(r: &mut Reader<'_>, max_mods: usize) -> Result<BTreeMap<String, Properties>> {
    // Handed-over lists of several payloads can name more properties per mod.
    let max_properties = if max_mods == MAX_MODS {
        MAX_PROPERTIES
    } else {
        MAX_STORED
    };
    let mut mods = BTreeMap::new();
    // A name and a count take at least two bytes, a name and a value too.
    for _ in 0..r.len_prefix("mods", max_mods, 2)? {
        let name = name(r, MAX_MOD_NAME)?;
        let mut properties = Properties::new();
        for _ in 0..r.len_prefix("mod properties", max_properties, 2)? {
            let key = self::name(r, MAX_PROPERTY_NAME)?;
            properties.insert(key, r.string(MAX_VALUE)?.to_owned());
        }
        mods.insert(name, properties);
    }
    Ok(mods)
}

fn name(r: &mut Reader<'_>, max: usize) -> Result<String> {
    Ok(Identifier::new(r.string(max)?)?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(mods: &[(&str, &[(&str, &str)])]) -> Vec<u8> {
        let mut out = Vec::new();
        write_len(&mut out, mods.len());
        for (name, properties) in mods {
            write_str(&mut out, name);
            write_len(&mut out, properties.len());
            for (key, value) in *properties {
                write_str(&mut out, key);
                write_str(&mut out, value);
            }
        }
        out
    }

    #[test]
    fn payloads_add_up_within_vanillas_limits() {
        let mut mods = ClientMods::default();
        assert!(mods.append(&payload(&[])).is_ok());
        assert_eq!(mods, ClientMods::default());
        assert!(
            mods.append(&payload(&[
                ("sodium", &[("version", "1.2")]),
                ("fabric:api", &[])
            ]))
            .is_ok()
        );
        assert!(
            mods.append(&payload(&[("sodium", &[("sodium:build", "7")])]))
                .is_ok()
        );
        let list: Vec<(&str, usize)> = mods.iter().map(|(n, p)| (n, p.len())).collect();
        assert_eq!(list, [("fabric:api", 0), ("minecraft:sodium", 2)]);
        assert_eq!(ClientMods::decode(&mods.encode()), Ok(mods.clone()));

        assert!(
            mods.append(&payload(&[("sodium", &[("version", "1.3")])]))
                .is_err()
        );
        assert!(mods.append(&payload(&[("No Name", &[])])).is_err());
        let value = "a".repeat(129);
        assert!(
            mods.append(&payload(&[("a", &[("b", value.as_str())])]))
                .is_err()
        );
        let mut long = Vec::new();
        write_len(&mut long, MAX_MODS + 1);
        assert!(mods.append(&long).is_err());
        let mut trailing = payload(&[]);
        trailing.push(0);
        assert!(mods.append(&trailing).is_err());
    }
}
