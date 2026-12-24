//! [`Data`] as bytes: CBOR (RFC 8949) with exactly the types of [`Data`]. Written in the shortest
//! form, fields in the order of their names' bytes, numbers with a point as 64 bits. Read are
//! numbers with a point of every length; tags, lengths left open, other keys than text and a field
//! that comes twice are refused.

use std::collections::BTreeMap;

use super::data::Data;
use crate::error::{Error, ErrorCode, Result};

/// How deep lists and fields may lie in each other.
pub(super) const MAX_DEPTH: usize = 32;

const INT: u8 = 0;
const NEGATIVE: u8 = 1;
const BYTES: u8 = 2;
const TEXT: u8 = 3;
const LIST: u8 = 4;
const FIELDS: u8 = 5;
const SIMPLE: u8 = 7;

/// The bytes of `data`; [`ErrorCode::Limit`] when it lies deeper than [`MAX_DEPTH`].
pub(super) fn encode(data: &Data) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write(data, 0, &mut out)?;
    Ok(out)
}

/// The value `bytes` hold; [`ErrorCode::InvalidArgument`] when they hold none or more than one.
pub(super) fn decode(bytes: &[u8]) -> Result<Data> {
    let mut reader = Reader { rest: bytes };
    let data = reader.value(0)?;
    if reader.rest.is_empty() {
        Ok(data)
    } else {
        Err(broken("there is more behind it"))
    }
}

fn broken(why: &str) -> Error {
    Error::new(
        ErrorCode::InvalidArgument,
        format!("the data is not readable: {why}"),
    )
}

/// The depth of the values inside a list or fields at `depth`.
fn deeper(depth: usize) -> Option<usize> {
    (depth < MAX_DEPTH).then_some(depth + 1)
}

/// Writes the start of a value: its kind and a number (its value or its length).
fn head(kind: u8, n: u64, out: &mut Vec<u8>) {
    let kind = kind << 5;
    let be = n.to_be_bytes();
    match n {
        0..=23 => out.push(kind | be[7]),
        24..=0xff => out.extend_from_slice(&[kind | 0x18, be[7]]),
        0x100..=0xffff => {
            out.push(kind | 0x19);
            out.extend_from_slice(&be[6..]);
        }
        0x1_0000..=0xffff_ffff => {
            out.push(kind | 0x1a);
            out.extend_from_slice(&be[4..]);
        }
        _ => {
            out.push(kind | 0x1b);
            out.extend_from_slice(&be);
        }
    }
}

fn write_text(text: &str, out: &mut Vec<u8>) {
    head(TEXT, text.len() as u64, out);
    out.extend_from_slice(text.as_bytes());
}

fn write(data: &Data, depth: usize, out: &mut Vec<u8>) -> Result<()> {
    let too_deep = || {
        Error::new(
            ErrorCode::Limit,
            format!("the data lies deeper than {MAX_DEPTH} lists and fields"),
        )
    };
    match data {
        Data::Null => out.push(0xf6),
        Data::Bool(v) => out.push(0xf4 | u8::from(*v)),
        Data::Int(v) => match u64::try_from(*v) {
            Ok(v) => head(INT, v, out),
            Err(_) => head(NEGATIVE, v.unsigned_abs() - 1, out),
        },
        Data::Float(v) => {
            out.push(0xfb);
            out.extend_from_slice(&v.to_bits().to_be_bytes());
        }
        Data::Text(v) => write_text(v, out),
        Data::Bytes(v) => {
            head(BYTES, v.len() as u64, out);
            out.extend_from_slice(v);
        }
        Data::List(v) => {
            let depth = deeper(depth).ok_or_else(too_deep)?;
            head(LIST, v.len() as u64, out);
            for item in v {
                write(item, depth, out)?;
            }
        }
        Data::Fields(v) => {
            let depth = deeper(depth).ok_or_else(too_deep)?;
            head(FIELDS, v.len() as u64, out);
            for (name, value) in v {
                write_text(name, out);
                write(value, depth, out)?;
            }
        }
    }
    Ok(())
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or_else(|| broken("it ends too early"))?;
        self.rest = rest;
        Ok(taken)
    }

    fn number<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    /// The start of a value: its kind, the low bits of its first byte and its number.
    fn head(&mut self) -> Result<(u8, u8, u64)> {
        let [first] = self.number()?;
        let low = first & 0x1f;
        let n = match low {
            0..=23 => u64::from(low),
            24 => u64::from(u8::from_be_bytes(self.number()?)),
            25 => u64::from(u16::from_be_bytes(self.number()?)),
            26 => u64::from(u32::from_be_bytes(self.number()?)),
            27 => u64::from_be_bytes(self.number()?),
            _ => return Err(broken("a length is left open")),
        };
        Ok((first >> 5, low, n))
    }

    /// The bytes of a text or of bytes.
    fn bytes(&mut self, len: u64) -> Result<&'a [u8]> {
        self.take(usize::try_from(len).unwrap_or(usize::MAX))
    }

    fn text(&mut self, len: u64) -> Result<String> {
        let bytes = self.bytes(len)?;
        let text = std::str::from_utf8(bytes).map_err(|_| broken("a text is not UTF-8"))?;
        Ok(text.to_owned())
    }

    fn value(&mut self, depth: usize) -> Result<Data> {
        let (kind, low, n) = self.head()?;
        let inside = || deeper(depth).ok_or_else(|| broken("it lies too deep"));
        let int = |n: u64| i64::try_from(n).map_err(|_| broken("a number has more than 64 bits"));
        Ok(match kind {
            INT => Data::Int(int(n)?),
            NEGATIVE => Data::Int(-1 - int(n)?),
            BYTES => Data::Bytes(self.bytes(n)?.to_vec()),
            TEXT => Data::Text(self.text(n)?),
            // Every item takes a byte at least, so a wrong count ends with the data; nothing is
            // reserved for it.
            LIST => {
                let depth = inside()?;
                let mut out = Vec::new();
                for _ in 0..n {
                    out.push(self.value(depth)?);
                }
                Data::List(out)
            }
            FIELDS => {
                let depth = inside()?;
                let mut out = BTreeMap::new();
                for _ in 0..n {
                    let (TEXT, _, len) = self.head()? else {
                        return Err(broken("a field's name is no text"));
                    };
                    let name = self.text(len)?;
                    let value = self.value(depth)?;
                    if out.insert(name, value).is_some() {
                        return Err(broken("a field is there twice"));
                    }
                }
                Data::Fields(out)
            }
            SIMPLE => match low {
                20 => Data::Bool(false),
                21 => Data::Bool(true),
                22 => Data::Null,
                #[allow(clippy::cast_possible_truncation, reason = "read as so many bits")]
                25 => Data::Float(half(n as u16)),
                #[allow(clippy::cast_possible_truncation, reason = "read as so many bits")]
                26 => Data::Float(f64::from(f32::from_bits(n as u32))),
                27 => Data::Float(f64::from_bits(n)),
                _ => return Err(broken("it has a type plugins do not exchange")),
            },
            _ => return Err(broken("it has a tag")),
        })
    }
}

/// A number with a point of 16 bits, exactly: every one of them is a double too.
fn half(bits: u16) -> f64 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = u64::from((bits >> 10) & 0x1f);
    let fraction = bits & 0x3ff;
    sign * match exponent {
        0 => f64::from(fraction) / SMALLEST_HALF_INVERSE,
        31 if fraction == 0 => f64::INFINITY,
        31 => f64::NAN,
        // The same number with the wider exponent (bias 1023, not 15) and fraction (52 bits, not 10).
        _ => f64::from_bits((exponent + 1023 - 15) << 52 | u64::from(fraction) << 42),
    }
}

/// 2^24: the smallest number of 16 bits above zero is 2^-24.
const SMALLEST_HALF_INVERSE: f64 = 16_777_216.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;

    /// The bytes of it are the same in every SDK (soulshale-wasm tests them too).
    fn sample() -> Data {
        data!({
            "item": "diamond",
            "price": 12.5,
            "done": true,
            "none": (),
            "bin": Data::bytes([0, 1, 255]),
            "list": data!([1, -64, 65536, data!({})]),
            "min": i64::MIN,
        })
    }

    #[test]
    fn data_survives_the_way_as_bytes() {
        let data = sample();
        let bytes = encode(&data).expect("it is flat");
        assert_eq!(decode(&bytes), Ok(data));
        // The names are in order, the numbers short.
        let hex = bytes
            .iter()
            .fold(String::new(), |hex, b| hex + &format!("{b:02x}"));
        assert_eq!(
            hex,
            "a76362696e430001ff64646f6e65f5646974656d676469616d6f6e64646c6973748401383f1a00010000\
             a0636d696e3b7fffffffffffffff646e6f6e65f6657072696365fb4029000000000000"
        );
    }

    #[test]
    fn shorter_numbers_with_a_point_are_read() {
        for (bytes, value) in [
            (&[0xf9, 0x3e, 0x00][..], 1.5),
            (&[0xf9, 0x00, 0x01], 1.0 / 16_777_216.0),
            (&[0xf9, 0x7b, 0xff], 65504.0),
            (&[0xf9, 0x84, 0x00], -1.0 / 16_384.0),
            (&[0xf9, 0xfc, 0x00], f64::NEG_INFINITY),
            (&[0xfa, 0xc0, 0x20, 0, 0], -2.5),
        ] {
            assert_eq!(decode(bytes), Ok(Data::Float(value)));
        }
    }

    #[test]
    fn anything_else_is_refused_without_a_panic() {
        for bytes in [
            &[][..],
            &[0x61],                         // a text without its byte
            &[0x61, 0xff],                   // no UTF-8
            &[0x01, 0x01],                   // two values
            &[0x9f, 0x01, 0xff],             // a list with an open length
            &[0xa1, 0x01, 0x01],             // a number as a name
            &[0xa2, 0x60, 0x01, 0x60, 0x02], // a field twice
            &[0xc0, 0x60],                   // a tag
            &[0xf7],                         // undefined
            &[0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[0x3b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ] {
            assert!(decode(bytes).is_err(), "{bytes:02x?}");
        }
        let nested = |depth: usize| {
            let mut bytes = vec![0x81; depth];
            bytes.push(0x01);
            bytes
        };
        let deepest = decode(&nested(MAX_DEPTH)).expect("it is allowed");
        assert_eq!(encode(&deepest), Ok(nested(MAX_DEPTH)));
        assert!(encode(&Data::List(vec![deepest])).is_err());
        assert!(decode(&nested(MAX_DEPTH + 1)).is_err());
        assert!(decode(&nested(1 << 20)).is_err());
    }
}
