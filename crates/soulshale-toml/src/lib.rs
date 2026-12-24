//! Reads TOML files people write, with errors that name the place and the reason but never the
//! file's content.
//!
//! Configuration files hold passwords and keys, and logs get shared: the errors of `toml` and
//! `toml_edit` print the whole broken line. Everything that reads a configuration goes through
//! [`parse`] or [`document`] (`cargo xtask lints` checks it), and an error about a value names
//! its type ([`kind`]), not the value.

use std::ops::Range;

use toml::{Table, Value};
use toml_edit::DocumentMut;

/// Parses a file: its values, or `line 3, column 11: <reason>`.
pub fn parse(text: &str) -> Result<Table, String> {
    text.parse()
        .map_err(|e: toml::de::Error| place(text, e.message(), e.span()))
}

/// Parses a file to edit it with its comments and formatting; errors like [`parse`].
pub fn document(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| place(text, e.message(), e.span()))
}

/// One value in TOML's syntax, `None` when it is none.
pub fn value(text: &str) -> Option<Value> {
    text.parse().ok()
}

/// The type of a value for an error about it: `found a string`.
pub fn kind(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "a string",
        Value::Integer(_) => "an integer",
        Value::Float(_) => "a decimal number",
        Value::Boolean(_) => "true or false",
        Value::Datetime(_) => "a date",
        Value::Array(_) => "a list",
        Value::Table(_) => "a table",
    }
}

/// `message` with the line and column (from 1) where `span` starts in `text`. The messages of a
/// parsed table name what was expected, never what the file holds.
fn place(text: &str, message: &str, span: Option<Range<usize>>) -> String {
    let message = reason(message);
    let Some(before) = span.and_then(|s| text.get(..s.start)) else {
        return message;
    };
    let line = before.matches('\n').count() + 1;
    let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
    format!("line {line}, column {column}: {message}")
}

/// The reason of a syntax error on one line. A text without quotes that starts like a number, a
/// date or a boolean is reported as a broken one: say what is most likely missing.
fn reason(message: &str) -> String {
    let message = message.trim().replace('\n', ", ");
    let message = message
        .strip_suffix(", expected nothing")
        .unwrap_or(&message);
    let bare = [
        "invalid float",
        "invalid integer",
        "invalid mantissa",
        "invalid fraction",
        "invalid exponent",
        "invalid date",
        "invalid time",
        "invalid boolean",
    ];
    if bare.iter().any(|kind| message.starts_with(kind)) {
        format!("{message} (text needs quotes)")
    } else {
        message.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "0f9aSECRETb7";

    /// Whatever breaks the line with the secret, the error shows the place and not the secret.
    #[test]
    fn errors_name_the_place_but_never_the_content() {
        for line in [
            "api-key = 0f9aSECRETb7",
            "api-key = SECRET",
            "api-key = \"0f9aSECRETb7",
            "api-key = '0f9aSECRETb7",
            "api-key = 0f9aSECRETb7\"",
            "api-key = \"0f9aSECRETb7\" x",
            "api-key = \"0f9aSECRETb7\\q\"",
            "api-key = \"\"\"0f9aSECRETb7",
            "api-key = [\"0f9aSECRETb7\"",
            "api-key = [0f9aSECRETb7]",
            "api-key = { a = 0f9aSECRETb7 }",
            "api-key = 12SECRET",
            "api-key = 2024-01-SECRET",
            "api-key : 0f9aSECRETb7",
            "api-key 0f9aSECRETb7",
            "0f9aSECRETb7",
            "= 0f9aSECRETb7",
            "[0f9aSECRETb7",
            "first = \"0f9aSECRETb7\"",
            "first.api-key = \"0f9aSECRETb7\"",
            "[first]\napi-key = \"0f9aSECRETb7\"",
        ] {
            let text = format!("# ä\nfirst = 1\n{line}\n");
            let table = parse(&text).expect_err(line);
            let document = document(&text).expect_err(line);
            for error in [table, document] {
                assert!(!error.contains("SECRET"), "{line}: {error}");
                assert!(error.starts_with("line "), "{line}: {error}");
                assert!(!error.contains('\n'), "{line}: {error}");
            }
        }
        let error = parse(&format!("# ä\na = 1\n  \"ä\" = {SECRET}\n")).expect_err("no value");
        assert_eq!(
            error,
            "line 3, column 10: invalid float (text needs quotes)"
        );
    }
}
