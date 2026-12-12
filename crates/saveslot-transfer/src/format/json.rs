//! JSON array and NDJSON writers.

use std::io::{self, Write};

use saveslot_core::{Cell, ColumnMeta, TypeClass, classify};

use super::RowWriter;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct JsonOptions {
    /// Numbers and booleans become JSON numbers/booleans and `json`/`jsonb` is embedded as JSON.
    /// Everything else (and anything that does not parse) stays a string.
    pub typed: bool,
}

pub struct JsonWriter<W: Write> {
    out: W,
    opts: JsonOptions,
    array: bool,
    keys: Vec<String>,
    classes: Vec<TypeClass>,
    wrote_any: bool,
    began: bool,
}

impl<W: Write> JsonWriter<W> {
    pub fn new(out: W, opts: JsonOptions, array: bool) -> Self {
        Self {
            out,
            opts,
            array,
            keys: Vec::new(),
            classes: Vec::new(),
            wrote_any: false,
            began: false,
        }
    }
}

/// Make column names unique (`a`, `a_2`, …): duplicate keys are legal JSON but most readers keep
/// only one of them.
fn unique_keys(columns: &[ColumnMeta]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    columns
        .iter()
        .map(|c| {
            let mut key = c.name.clone();
            let mut n = 2;
            while !seen.insert(key.clone()) {
                key = format!("{}_{n}", c.name);
                n += 1;
            }
            key
        })
        .collect()
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn is_json_number(s: &str) -> bool {
    matches!(
        serde_json::from_str::<serde_json::Value>(s),
        Ok(serde_json::Value::Number(_))
    )
}

/// One cell as JSON text, per the typing option.
pub fn json_value(cell: &Cell, class: TypeClass, typed: bool) -> String {
    let Some(s) = cell.as_str() else {
        return "null".into();
    };
    if typed {
        match class {
            TypeClass::Number if is_json_number(s) => return s.to_owned(),
            TypeClass::Bool => match s {
                "t" | "true" => return "true".into(),
                "f" | "false" => return "false".into(),
                _ => {}
            },
            TypeClass::Json if serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok() => {
                return s.trim().to_owned();
            }
            _ => {}
        }
    }
    json_string(s)
}

impl<W: Write> RowWriter for JsonWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        self.keys = unique_keys(columns)
            .iter()
            .map(|k| json_string(k))
            .collect();
        self.classes = columns
            .iter()
            .map(|c| c.type_name.as_deref().map_or(TypeClass::Text, classify))
            .collect();
        self.began = true;
        if self.array {
            self.out.write_all(b"[")?;
        }
        Ok(())
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        let mut buf = String::new();
        for row in rows {
            if self.array {
                buf.push_str(if self.wrote_any { ",\n" } else { "\n" });
            }
            buf.push('{');
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                buf.push_str(&self.keys[i]);
                buf.push(':');
                let class = self.classes.get(i).copied().unwrap_or(TypeClass::Text);
                buf.push_str(&json_value(cell, class, self.opts.typed));
            }
            buf.push('}');
            if !self.array {
                buf.push('\n');
            }
            self.wrote_any = true;
        }
        self.out.write_all(buf.as_bytes())
    }

    fn finish(&mut self) -> io::Result<()> {
        if self.array {
            self.out
                .write_all(if self.wrote_any { b"\n]\n" } else { b"]\n" })?;
        }
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::test_util::*;
    use crate::format::{ExportFormat, ExportOptions};

    fn json(opts: JsonOptions, array: bool, rows: &[Vec<Cell>]) -> String {
        run(
            &ExportOptions {
                format: if array {
                    ExportFormat::Json
                } else {
                    ExportFormat::Ndjson
                },
                json: opts,
                ..Default::default()
            },
            &cols(&[
                ("n", "integer"),
                ("f", "boolean"),
                ("j", "jsonb"),
                ("s", "text"),
            ]),
            rows,
        )
    }

    #[test]
    fn json_untyped_is_all_strings() {
        let out = json(
            JsonOptions::default(),
            true,
            &[row(&[Some("1"), Some("t"), Some("{\"a\":1}"), None])],
        );
        assert_eq!(
            out,
            "[\n{\"n\":\"1\",\"f\":\"t\",\"j\":\"{\\\"a\\\":1}\",\"s\":null}\n]\n"
        );
    }

    #[test]
    fn json_typed_uses_numbers_bools_and_embeds_json() {
        let rows = vec![
            row(&[Some("42"), Some("t"), Some("{\"a\": [1, 2]}"), Some("x\"y")]),
            row(&[Some("-1.5e3"), Some("false"), Some("not json"), None]),
            row(&[Some("NaN"), None, None, Some("é\n")]),
        ];
        let out = json(JsonOptions { typed: true }, false, &rows);
        let lines: Vec<serde_json::Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).expect("every line is valid JSON"))
            .collect();
        assert_eq!(lines[0]["n"], 42);
        assert_eq!(lines[0]["f"], true);
        assert_eq!(lines[0]["j"]["a"][1], 2);
        assert_eq!(lines[0]["s"], "x\"y");
        assert_eq!(lines[1]["n"].as_f64(), Some(-1500.0));
        assert_eq!(lines[1]["f"], false);
        assert_eq!(
            lines[1]["j"], "not json",
            "invalid JSON falls back to a string"
        );
        assert_eq!(lines[2]["n"], "NaN", "non-finite numbers stay strings");
        assert!(lines[2]["f"].is_null() && lines[2]["j"].is_null());
        assert_eq!(lines[2]["s"], "é\n");
    }

    #[test]
    fn json_array_shapes_and_duplicate_columns() {
        let o = ExportOptions {
            format: ExportFormat::Json,
            ..Default::default()
        };
        assert_eq!(run(&o, &cols(&[("a", "text")]), &[]), "[]\n");
        let out = run(
            &o,
            &cols(&[("a", "text"), ("a", "text"), ("a_2", "text")]),
            &[row(&[Some("1"), Some("2"), Some("3")])],
        );
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(
            v[0].as_object().unwrap().len(),
            3,
            "keys stay unique: {out}"
        );
    }
}
