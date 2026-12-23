//! The lists of the generator against the ABI: which functions are safe.

use std::collections::{BTreeMap, BTreeSet};

use soulshale_abi::UNITS;
use soulshale_abi::layout::normalize;

use super::generate::{CHECKED, KEPT, PLAIN};
use super::{Record, covered};

/// Parameter types that are safe although the ABI gives them pointers.
const EXCEPTIONS: [(&str, &str); 6] = [
    ("Str", "the SDK takes a `&str`"),
    ("Bytes", "the SDK takes a `&[u8]`"),
    ("Text", "the SDK takes a `&Text` of its own"),
    ("Ctx", "the SDK takes a `&Ctx` of its own"),
    ("Ptr", "only unsafe code makes a `RawPtr`"),
    ("ItemsMut<Value>", "the host only overwrites the values"),
];

/// The types of the ABI by name: a record's field types or the aliased type.
struct Types(BTreeMap<&'static str, Vec<String>>);

impl Types {
    fn new() -> Types {
        let mut types = BTreeMap::new();
        for (_, unit) in UNITS {
            for t in unit.types {
                types.insert(t.name, vec![normalize(t.definition)]);
            }
            for s in unit.structs {
                let fields = s.fields.iter().map(|f| normalize(f.ty)).collect();
                types.insert(s.name, fields);
            }
        }
        Types(types)
    }

    /// Whether a type is, or contains, something for which `found` holds.
    fn any(&self, ty: &str, found: &dyn Fn(&str) -> bool) -> bool {
        if found(ty) {
            return true;
        }
        if let Some(element) = ty.strip_prefix('[').and_then(|t| t.split(';').next()) {
            return self.any(element, found);
        }
        if let Some((_, inner)) = ty.strip_suffix('>').and_then(|t| t.split_once('<')) {
            return self.any(inner, found);
        }
        (self.0.get(ty)).is_some_and(|parts| parts.iter().any(|part| self.any(part, found)))
    }

    /// A pointer, a function, a pair of pointer and length, or a type the ABI does not declare
    /// as data: everything that is not known to be plain.
    fn points(&self, ty: &str) -> bool {
        const NUMBERS: [&str; 11] = [
            "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64", "usize",
        ];
        self.any(ty, &|t| {
            let known = NUMBERS.contains(&t) || t.starts_with('[') || self.0.contains_key(t);
            !known || t.contains('*') || t.contains("fn(")
        })
    }
}

/// `In<T>` and the like as wrapper and `T`; a type passed by value has no wrapper.
fn split(ty: &str) -> (&str, &str) {
    (ty.strip_suffix('>').and_then(|t| t.split_once('<'))).unwrap_or(("", ty))
}

/// The parameter types of all functions, each with the functions that take it.
fn parameters() -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (area, unit) in UNITS {
        for f in unit.interfaces.iter().flat_map(|i| i.functions) {
            for p in &f.params[1..] {
                let of = out.entry(normalize(p.ty)).or_default();
                of.push(format!("{area}::{}", f.name));
            }
        }
    }
    out
}

/// A type listed as plain has no pointers, so no function that takes pointers is safe by
/// accident; and a function that takes none is not `unsafe` without a reason.
#[test]
fn only_plain_parameters_are_safe() {
    let types = Types::new();
    let excepted = |ty: &str| EXCEPTIONS.iter().any(|(t, _)| *t == ty);
    let mut wrong = Vec::new();
    let parameters = parameters();
    for (ty, functions) in &parameters {
        let points = types.points(split(ty).1) && !excepted(ty);
        if points == PLAIN.contains(&ty.as_str()) {
            let what = if points { "has pointers" } else { "has none" };
            wrong.push(format!("{ty} {what} ({})", functions.join(", ")));
        }
    }
    for ty in PLAIN.iter().filter(|ty| !parameters.contains_key(**ty)) {
        wrong.push(format!("{ty} is no parameter type"));
    }
    assert!(
        wrong.is_empty(),
        "`plain_types!` in generate.rs does not fit the ABI:\n{}",
        wrong.join("\n")
    );
}

/// Every plain record with a `size` is checked for it, and the types with functions are the
/// ones documented to be kept.
#[test]
fn records_are_checked_and_functions_are_documented_as_kept() {
    let types = Types::new();
    let sizes: BTreeSet<&str> = (UNITS.iter().flat_map(|(_, unit)| unit.structs))
        .filter(|s| s.fields.first().is_some_and(|f| f.name == "size"))
        .map(|s| s.name)
        .collect();
    let (mut checked, mut kept) = (BTreeSet::new(), BTreeSet::new());
    for ty in parameters().keys() {
        let (wrap, inner) = split(ty);
        if !types.points(inner) {
            if ["In", "Opt", "InOut"].contains(&wrap) && sizes.contains(inner) {
                checked.insert(inner.to_owned());
            }
        } else if types.any(inner, &|t| t.contains("fn(")) && inner != "HostedLock" {
            kept.insert(inner.to_owned());
        }
    }
    let list = |types: &[&str]| types.iter().map(|t| (*t).to_owned()).collect();
    assert_eq!(checked, list(CHECKED), "`records` in generate.rs");
    assert_eq!(kept, list(KEPT), "`kept` in generate.rs");
}

#[test]
fn a_record_that_claims_to_be_longer_is_refused() {
    struct Claims(u32);
    impl Record for Claims {
        fn size(&self) -> u32 {
            self.0
        }
    }
    assert!(covered(&Claims(4)).is_ok());
    assert!(covered(&Claims(5)).is_err());
    assert!(covered(None::<&Claims>).is_ok());
}
