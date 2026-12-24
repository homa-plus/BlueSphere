//! [`Data`]: what plugins send each other.

use std::collections::BTreeMap;

use soulshale_abi::Uuid;

use super::cbor;
use crate::error::{Error, ErrorCode, Result};

/// What plugins send each other: requests, answers and the content of plugin events. Make it with
/// [`data!`](crate::data!), read it with [`Data::get`].
///
/// It has only what every language has. A player or an entity goes as its [`Uuid`] (a text), an
/// item as its NBT or its key and count: handles mean nothing in another plugin.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Data {
    /// Nothing.
    #[default]
    Null,
    /// Yes or no.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A number with a point.
    Float(f64),
    /// A text.
    Text(String),
    /// Bytes.
    Bytes(Vec<u8>),
    /// A list.
    List(Vec<Data>),
    /// Values by name.
    Fields(BTreeMap<String, Data>),
}

/// Makes [`Data`]: `data!({ "item": "diamond", "count": 3 })`, `data!([1, 2])` or
/// `data!(value)`. Fields inside a field need a `data!` of their own.
#[macro_export]
macro_rules! data {
    ({ $($name:literal : $value:expr),* $(,)? }) => {
        $crate::calls::Data::Fields(::std::collections::BTreeMap::from([
            $((::std::string::String::from($name), $crate::calls::Data::from($value))),*
        ]))
    };
    ([ $($value:expr),* $(,)? ]) => {
        $crate::calls::Data::List(::std::vec![$($crate::calls::Data::from($value)),*])
    };
    ($value:expr) => {
        $crate::calls::Data::from($value)
    };
}

impl Data {
    /// Bytes (a `Vec<u8>` becomes a list of numbers).
    pub fn bytes(bytes: impl Into<Vec<u8>>) -> Data {
        Data::Bytes(bytes.into())
    }

    /// The value of a field: `data.get::<f64>("price")?`. An `Option` is `None` when the field is
    /// missing or null.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] when the field is missing or has another type.
    pub fn get<T: FromData>(&self, field: &str) -> Result<T> {
        match self.field(field) {
            Some(value) => T::from_data(value).map_err(|e| {
                let why = e.message().unwrap_or("it has another type");
                invalid(format!("the field {field}: {why}"))
            }),
            None => T::missing().ok_or_else(|| invalid(format!("the field {field} is missing"))),
        }
    }

    /// The value as a Rust type: `data.to::<Vec<String>>()?`.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] when it has another type.
    pub fn to<T: FromData>(&self) -> Result<T> {
        T::from_data(self)
    }

    /// The field of that name.
    pub fn field(&self, name: &str) -> Option<&Data> {
        match self {
            Data::Fields(fields) => fields.get(name),
            _ => None,
        }
    }

    /// The bytes, when it is bytes.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Data::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    /// It as CBOR, for data that goes another way than a call: a file, a socket.
    ///
    /// # Errors
    /// [`ErrorCode::Limit`] when it lies deeper than 32 lists and fields.
    pub fn encode(&self) -> Result<Vec<u8>> {
        cbor::encode(self)
    }

    /// Reads what [`Data::encode`] wrote, here or in another plugin.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] for anything else.
    pub fn decode(bytes: &[u8]) -> Result<Data> {
        cbor::decode(bytes)
    }

    fn kind(&self) -> &'static str {
        match self {
            Data::Null => "nothing",
            Data::Bool(_) => "yes or no",
            Data::Int(_) => "a whole number",
            Data::Float(_) => "a number with a point",
            Data::Text(_) => "a text",
            Data::Bytes(_) => "bytes",
            Data::List(_) => "a list",
            Data::Fields(_) => "fields",
        }
    }
}

fn invalid(message: String) -> Error {
    Error::new(ErrorCode::InvalidArgument, message)
}

fn other(wanted: &str, data: &Data) -> Error {
    invalid(format!("it is {}, not {wanted}", data.kind()))
}

/// A type [`Data`] can become ([`Data::get`]).
pub trait FromData: Sized {
    /// The value of `data`.
    ///
    /// # Errors
    /// [`ErrorCode::InvalidArgument`] when it has another type.
    fn from_data(data: &Data) -> Result<Self>;

    /// The value of a field that is missing, when that is allowed.
    fn missing() -> Option<Self> {
        None
    }
}

macro_rules! numbers {
    ($($t:ty)*) => {$(
        impl From<$t> for Data {
            fn from(v: $t) -> Data {
                Data::Int(i64::from(v))
            }
        }
        impl FromData for $t {
            fn from_data(data: &Data) -> Result<$t> {
                let Data::Int(v) = data else {
                    return Err(other("a whole number", data));
                };
                <$t>::try_from(*v)
                    .map_err(|_| invalid(format!("{v} is no {}", stringify!($t))))
            }
        }
    )*};
}
numbers!(i8 i16 i32 i64 u8 u16 u32);

impl From<()> for Data {
    fn from((): ()) -> Data {
        Data::Null
    }
}

impl From<bool> for Data {
    fn from(v: bool) -> Data {
        Data::Bool(v)
    }
}

impl From<f32> for Data {
    fn from(v: f32) -> Data {
        Data::Float(f64::from(v))
    }
}

impl From<f64> for Data {
    fn from(v: f64) -> Data {
        Data::Float(v)
    }
}

impl From<&str> for Data {
    fn from(v: &str) -> Data {
        Data::Text(v.to_owned())
    }
}

impl From<String> for Data {
    fn from(v: String) -> Data {
        Data::Text(v)
    }
}

impl From<&String> for Data {
    fn from(v: &String) -> Data {
        Data::Text(v.clone())
    }
}

impl From<Uuid> for Data {
    fn from(v: Uuid) -> Data {
        let hex = format!("{:032x}", v.to_u128());
        let parts = [
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..],
        ];
        Data::Text(parts.join("-"))
    }
}

impl<T: Into<Data>> From<Vec<T>> for Data {
    fn from(v: Vec<T>) -> Data {
        Data::List(v.into_iter().map(Into::into).collect())
    }
}

impl<T: Into<Data>> From<Option<T>> for Data {
    fn from(v: Option<T>) -> Data {
        v.map_or(Data::Null, Into::into)
    }
}

impl FromData for Data {
    fn from_data(data: &Data) -> Result<Data> {
        Ok(data.clone())
    }
}

impl FromData for bool {
    fn from_data(data: &Data) -> Result<bool> {
        match data {
            Data::Bool(v) => Ok(*v),
            _ => Err(other("yes or no", data)),
        }
    }
}

impl FromData for f64 {
    /// A whole number too: other languages write 5.0 as 5.
    #[allow(
        clippy::cast_precision_loss,
        reason = "asked for as a number with a point"
    )]
    fn from_data(data: &Data) -> Result<f64> {
        match data {
            Data::Float(v) => Ok(*v),
            Data::Int(v) => Ok(*v as f64),
            _ => Err(other("a number", data)),
        }
    }
}

impl FromData for String {
    fn from_data(data: &Data) -> Result<String> {
        match data {
            Data::Text(v) => Ok(v.clone()),
            _ => Err(other("a text", data)),
        }
    }
}

impl FromData for Uuid {
    fn from_data(data: &Data) -> Result<Uuid> {
        let Data::Text(text) = data else {
            return Err(other("a UUID", data));
        };
        let hex = text.replace('-', "");
        let digits = hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        digits
            .then(|| u128::from_str_radix(&hex, 16).ok())
            .flatten()
            .map(Uuid::from_u128)
            .ok_or_else(|| invalid(format!("{text:?} is no UUID")))
    }
}

impl<T: FromData> FromData for Vec<T> {
    fn from_data(data: &Data) -> Result<Vec<T>> {
        match data {
            Data::List(items) => items.iter().map(T::from_data).collect(),
            _ => Err(other("a list", data)),
        }
    }
}

impl<T: FromData> FromData for Option<T> {
    fn from_data(data: &Data) -> Result<Option<T>> {
        match data {
            Data::Null => Ok(None),
            data => T::from_data(data).map(Some),
        }
    }

    fn missing() -> Option<Option<T>> {
        Some(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_read_as_what_they_are() {
        let player = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
        let data = data!({
            "price": 5,
            "player": player,
            "tags": vec!["a", "b"],
            "none": None::<i32>,
        });
        assert_eq!(data.get::<f64>("price"), Ok(5.0));
        assert_eq!(
            data.get::<Uuid>("player").map(Uuid::to_u128),
            Ok(player.to_u128())
        );
        assert_eq!(
            data.get::<String>("player").as_deref(),
            Ok("01234567-89ab-cdef-0123-456789abcdef")
        );
        assert_eq!(
            data.get::<Vec<String>>("tags"),
            Ok(vec!["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(data.get::<Option<i32>>("none"), Ok(None));
        assert_eq!(data.get::<Option<i32>>("nowhere"), Ok(None));
        assert_eq!(
            data!({ "n": 300 }).get::<u8>("n").map_err(|e| e.code()),
            Err(ErrorCode::InvalidArgument)
        );
        let missing = data.get::<i32>("count").expect_err("it is not there");
        assert_eq!(missing.message(), Some("the field count is missing"));
        let text = data.get::<bool>("price").expect_err("a number");
        assert_eq!(
            text.message(),
            Some("the field price: it is a whole number, not yes or no")
        );
    }
}
