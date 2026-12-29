//! The helpers templates get (ADR-050), each a thin wrapper over the quoting and formatting the
//! built-in formats use, so a template cannot escape differently from them. Every helper is both a
//! function (`quote_ident(c.name)`) and a filter (`c.name | quote_ident`). NULL (`none`) becomes
//! an empty string, except in `quote_literal` (`NULL`) and `json` (`null`).

use minijinja::value::Kwargs;
use minijinja::{Environment, Error, ErrorKind, Value};
use saveslot_core::Dialect;
use saveslot_core::column_format::{ZoneDisplay, format_datetime, format_number, valid_pattern};
use saveslot_core::extract::{md_cell, xml_text};

/// How `{{ v }}` writes a value: as Jinja does, except booleans are `true`/`false` (as SQL and
/// JSON write them) rather than Python's `True`/`False`, and `none` is empty.
pub(super) fn display(v: &Value) -> String {
    if v.kind() == minijinja::value::ValueKind::Bool {
        return if v.is_true() { "true" } else { "false" }.into();
    }
    if v.is_none() || v.is_undefined() {
        return String::new();
    }
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

fn text(v: &Value) -> Option<String> {
    (!v.is_none() && !v.is_undefined()).then(|| display(v))
}

fn invalid(m: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, m.into())
}

fn quote_ident(d: &dyn Dialect, v: &Value) -> Result<String, Error> {
    d.quote_ident(&text(v).unwrap_or_default())
        .map_err(|e| invalid(e.to_string()))
}

fn quote_literal(d: &dyn Dialect, v: &Value) -> String {
    if v.is_none() || v.is_undefined() {
        return "NULL".into();
    }
    if v.kind() == minijinja::value::ValueKind::Bool {
        return if v.is_true() { "TRUE" } else { "FALSE" }.into();
    }
    if v.kind() == minijinja::value::ValueKind::Number {
        let s = v.to_string();
        // NaN and infinities need quotes, as in the built-in SQL formats.
        if s.parse::<f64>().is_ok_and(f64::is_finite) {
            return s;
        }
        return d.literal(&s);
    }
    d.literal(&text(v).unwrap_or_default())
}

fn json(v: Value) -> Result<String, Error> {
    serde_json::to_string(&v).map_err(|e| invalid(e.to_string()))
}

/// The delimiter may be given by name: `csv_escape(v, delimiter=";")`.
fn csv_escape(v: Value, delimiter: Option<String>, named: Kwargs) -> Result<String, Error> {
    let by_name: Option<String> = named.get("delimiter")?;
    named.assert_all_used()?;
    let s = text(&v).unwrap_or_default();
    let d = delimiter.or(by_name).unwrap_or_else(|| ",".into());
    Ok(if s.contains(d.as_str()) || s.contains(['"', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    })
}

fn xml_escape(v: Value) -> String {
    xml_text(&text(&v).unwrap_or_default())
}

fn md_escape(v: Value) -> String {
    md_cell(&text(&v).unwrap_or_default())
}

/// `format_number(v, decimals, grouping)`: decimals rounded half up on the exact text,
/// thousands separated by commas. Values that are not plain decimals are returned unchanged.
fn number(v: Value, decimals: Option<u8>, grouping: Option<bool>) -> String {
    let Some(s) = text(&v) else {
        return String::new();
    };
    format_number(&s, grouping.unwrap_or(false), decimals).unwrap_or(s)
}

/// `format_date(v, pattern)` with a `strftime` pattern (`%d.%m.%Y`). Timestamps with an offset
/// keep it. Values that are not dates or times are returned unchanged.
fn date(v: Value, pattern: String) -> Result<String, Error> {
    if !valid_pattern(&pattern) {
        return Err(invalid(format!("{pattern:?} is not a valid date pattern")));
    }
    let Some(s) = text(&v) else {
        return Ok(String::new());
    };
    let utc = |_| chrono::FixedOffset::east_opt(0).unwrap_or_else(|| unreachable!());
    Ok(format_datetime(&s, Some(&pattern), ZoneDisplay::Session, &utc).unwrap_or(s))
}

pub(super) fn register(env: &mut Environment<'static>, d: &'static dyn Dialect) {
    macro_rules! both {
        ($name:literal, $f:expr) => {
            env.add_function($name, $f);
            env.add_filter($name, $f);
        };
    }
    both!("quote_ident", move |v: Value| quote_ident(d, &v));
    both!("quote_literal", move |v: Value| quote_literal(d, &v));
    both!("json", json);
    both!("csv_escape", csv_escape);
    both!("xml_escape", xml_escape);
    both!("md_escape", md_escape);
    both!("format_number", number);
    both!("format_date", date);
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_core::{EngineKind, dialect_for};

    #[test]
    fn names_are_quoted_as_the_source_does() {
        for (engine, quoted) in [
            (EngineKind::Postgres, "\"a`b\""),
            (EngineKind::Cockroach, "\"a`b\""),
            (EngineKind::Sqlite, "\"a`b\""),
            (EngineKind::MySql, "`a``b`"),
            (EngineKind::MariaDb, "`a``b`"),
        ] {
            let mut env = Environment::new();
            register(&mut env, dialect_for(engine));
            let r = |src: &str| env.render_str(src, ()).unwrap();
            assert_eq!(r("{{ quote_ident('a`b') }}"), quoted, "{engine:?}");
            assert_eq!(r("{{ 'a`b' | quote_ident }}"), quoted, "{engine:?}");
        }
    }

    #[test]
    fn helpers_quote_and_format_like_the_built_in_formats() {
        let mut env = Environment::new();
        register(&mut env, dialect_for(EngineKind::Postgres));
        let r = |src: &str| env.render_str(src, ()).unwrap();
        assert_eq!(r(r#"{{ quote_ident("Order Date") }}"#), "\"Order Date\"");
        assert_eq!(r(r#"{{ "it's" | quote_literal }}"#), "'it''s'");
        assert_eq!(
            r("{{ none | quote_literal }} {{ true | quote_literal }} {{ 3 | quote_literal }}"),
            "NULL TRUE 3"
        );
        assert_eq!(r(r#"{{ "a\\b" | quote_literal }}"#), "E'a\\\\b'");
        assert_eq!(r(r#"{{ json({"a": [1, none]}) }}"#), "{\"a\":[1,null]}");
        assert_eq!(
            r(
                r#"{{ "a,\"b\"" | csv_escape }} {{ "x;y" | csv_escape(";") }} {{ none | csv_escape }}|"#
            ),
            "\"a,\"\"b\"\"\" \"x;y\" |"
        );
        assert_eq!(
            r(r#"{{ "<a & b>" | xml_escape }} {{ "a|b" | md_escape }}"#),
            "&lt;a &amp; b&gt; a\\|b"
        );
        assert_eq!(
            r(r#"{{ "1234567.891" | format_number(2, true) }} {{ "NaN" | format_number(2) }}"#),
            "1,234,567.89 NaN"
        );
        assert_eq!(
            r(
                r#"{{ "2026-01-31" | format_date("%d.%m.%Y") }} {{ "2026-01-31 12:34:56+02" | format_date("%H:%M %z") }}"#
            ),
            "31.01.2026 12:34 +0200"
        );
        let bad = env.render_str(r#"{{ "2026-01-31" | format_date("%Q") }}"#, ());
        assert!(
            bad.unwrap_err()
                .to_string()
                .contains("not a valid date pattern")
        );
    }
}
