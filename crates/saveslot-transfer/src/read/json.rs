//! JSON imports: JSON lines (one object per line) and a JSON array of objects. Both stream: an
//! array is read element by element, never as a whole document. The columns are the keys of the
//! first [`SAMPLE`] objects in the order they first appear; a later object with a key outside them
//! is rejected rather than losing that value silently.
//!
//! Values become text cells as the server would print them: strings as is, numbers exactly as
//! written (read raw, never through `f64`, so a 30-digit `numeric` keeps every digit), booleans
//! `true`/`false`, `null` as NULL, objects and arrays as their JSON text.

use std::collections::VecDeque;
use std::io::BufRead;

use saveslot_core::Cell;
use serde::Deserialize;
use serde::de::{MapAccess, Visitor};
use serde_json::value::RawValue;

use super::{RecordSource, SourceRow};
use crate::error::TransferError;
use crate::policy::{Rejects, RowError};

/// Objects looked at to find the columns.
pub const SAMPLE: usize = 1_000;

/// An object's members in file order, values unparsed.
struct Object(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Object;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Object, A::Error> {
                let mut out: Vec<(String, Box<RawValue>)> = Vec::new();
                while let Some((k, v)) = m.next_entry::<String, Box<RawValue>>()? {
                    // A repeated key: the last value wins, as in most JSON readers.
                    match out.iter_mut().find(|(n, _)| *n == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Object(out))
            }
        }
        d.deserialize_map(V)
    }
}

type Item = Result<(u64, Option<u64>, Object), RowError>;

/// Where objects come from.
enum Objects<R> {
    Lines { r: R, line: u64, row: u64 },
    Array { r: R, row: u64, done: bool },
}

impl<R: BufRead> Objects<R> {
    /// The next object with its row and line, `Ok(None)` at the end. A row that is not an object
    /// is `Some(Err)`; a broken array is fatal.
    fn next(&mut self) -> Result<Option<Item>, TransferError> {
        match self {
            Objects::Lines { r, line, row } => loop {
                let mut buf = Vec::new();
                let n = r.read_until(b'\n', &mut buf).map_err(TransferError::Read)?;
                if n == 0 {
                    return Ok(None);
                }
                *line += 1;
                let text = buf.strip_suffix(b"\n").unwrap_or(&buf);
                let text = text.strip_suffix(b"\r").unwrap_or(text);
                let text = if *line == 1 {
                    text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text)
                } else {
                    text
                };
                if text.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                *row += 1;
                let err = |m: String| RowError::new(*row, Some(*line), m).with_raw(text.to_vec());
                let trimmed = text.trim_ascii_start();
                if !trimmed.starts_with(b"{") {
                    return Ok(Some(Err(err("the line is not a JSON object".into()))));
                }
                return Ok(Some(match serde_json::from_slice::<Object>(text) {
                    Ok(m) => Ok((*row, Some(*line), m)),
                    Err(e) => Err(err(format!("the line is not valid JSON: {e}"))),
                }));
            },
            Objects::Array { r, row, done } => {
                if *done {
                    return Ok(None);
                }
                let broken = |m: &str| TransferError::Read(std::io::Error::other(m.to_owned()));
                if *row == 0 {
                    skip_bom(r)?;
                    match next_byte(r)? {
                        Some(b'[') => {}
                        _ => return Err(broken("the file is not a JSON array")),
                    }
                    if peek_byte(r)? == Some(b']') {
                        r.consume(1);
                        *done = true;
                        return Ok(None);
                    }
                } else {
                    match next_byte(r)? {
                        Some(b',') => {}
                        Some(b']') => {
                            *done = true;
                            return Ok(None);
                        }
                        _ => return Err(broken("the JSON array is not closed")),
                    }
                }
                *row += 1;
                if peek_byte(r)? != Some(b'{') {
                    return Err(broken(&format!(
                        "element {} of the array is not an object",
                        *row
                    )));
                }
                let mut de = serde_json::Deserializer::from_reader(&mut *r);
                match Object::deserialize(&mut de) {
                    Ok(m) => Ok(Some(Ok((*row, None, m)))),
                    Err(e) => Err(broken(&format!(
                        "element {} of the array is not valid JSON: {e}",
                        *row
                    ))),
                }
            }
        }
    }
}

fn skip_bom<R: BufRead>(r: &mut R) -> Result<(), TransferError> {
    let buf = r.fill_buf().map_err(TransferError::Read)?;
    if buf.starts_with(b"\xEF\xBB\xBF") {
        r.consume(3);
    }
    Ok(())
}

/// The next byte that is not white space, without consuming it.
fn peek_byte<R: BufRead>(r: &mut R) -> Result<Option<u8>, TransferError> {
    loop {
        let buf = r.fill_buf().map_err(TransferError::Read)?;
        let Some(&b) = buf.first() else {
            return Ok(None);
        };
        if b.is_ascii_whitespace() {
            r.consume(1);
        } else {
            return Ok(Some(b));
        }
    }
}

fn next_byte<R: BufRead>(r: &mut R) -> Result<Option<u8>, TransferError> {
    let b = peek_byte(r)?;
    if b.is_some() {
        r.consume(1);
    }
    Ok(b)
}

/// A JSON value (as written in the file) as a text cell.
fn cell(v: &RawValue) -> Cell {
    let t = v.get().trim();
    match t.as_bytes().first() {
        None | Some(b'n') => Cell::Null,
        Some(b'"') => serde_json::from_str::<String>(t).map_or_else(|_| Cell::text(t), Cell::text),
        // Numbers, booleans, objects and arrays: their JSON text is the value.
        _ => Cell::text(t),
    }
}

pub struct JsonSource<R> {
    objects: Objects<R>,
    columns: Vec<String>,
    /// Sampled objects not yet handed out.
    pending: VecDeque<Item>,
}

impl<R: BufRead + Send> JsonSource<R> {
    pub fn lines(r: R) -> Result<Self, TransferError> {
        Self::sample(Objects::Lines { r, line: 0, row: 0 })
    }

    pub fn array(r: R) -> Result<Self, TransferError> {
        Self::sample(Objects::Array {
            r,
            row: 0,
            done: false,
        })
    }

    fn sample(mut objects: Objects<R>) -> Result<Self, TransferError> {
        let mut pending = VecDeque::new();
        let mut columns: Vec<String> = Vec::new();
        while pending.len() < SAMPLE {
            let Some(item) = objects.next()? else { break };
            if let Ok((_, _, m)) = &item {
                for (k, _) in &m.0 {
                    if !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
            pending.push_back(item);
        }
        Ok(Self {
            objects,
            columns,
            pending,
        })
    }

    fn row(&self, row: u64, line: Option<u64>, m: Object) -> Result<SourceRow, RowError> {
        if let Some((extra, _)) = m.0.iter().find(|(k, _)| !self.columns.contains(k)) {
            return Err(RowError::new(
                row,
                line,
                format!("it has the field {extra:?}, which the first {SAMPLE} rows do not have"),
            ));
        }
        let cells = self
            .columns
            .iter()
            .map(|c| {
                m.0.iter()
                    .find(|(k, _)| k == c)
                    .map_or(Cell::Null, |(_, v)| cell(v))
            })
            .collect();
        Ok(SourceRow { row, line, cells })
    }
}

impl<R: BufRead + Send> RecordSource for JsonSource<R> {
    fn columns(&self) -> &[String] {
        &self.columns
    }

    fn next_batch(
        &mut self,
        max: usize,
        rejects: &mut Rejects,
    ) -> Result<Vec<SourceRow>, TransferError> {
        let mut out = Vec::with_capacity(max.min(4096));
        while out.len() < max {
            let item = match self.pending.pop_front() {
                Some(i) => i,
                None => match self.objects.next()? {
                    Some(i) => i,
                    None => break,
                },
            };
            match item.and_then(|(row, line, m)| self.row(row, line, m)) {
                Ok(r) => out.push(r),
                Err(e) => rejects.reject(e)?,
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::ErrorPolicy;

    fn all(mut s: impl RecordSource) -> (Vec<String>, Vec<Vec<Option<String>>>, Vec<RowError>) {
        let mut rejects = Rejects::new(ErrorPolicy::SkipAndLog { max_errors: 100 }).unwrap();
        let mut rows = Vec::new();
        loop {
            let b = s.next_batch(2, &mut rejects).unwrap();
            if b.is_empty() {
                break;
            }
            rows.extend(b.into_iter().map(|r| {
                r.cells
                    .iter()
                    .map(|c| c.as_str().map(str::to_owned))
                    .collect()
            }));
        }
        (s.columns().to_vec(), rows, rejects.logged().to_vec())
    }

    #[test]
    fn json_lines_read_keys_in_order_and_reject_bad_lines() {
        let text = "\u{feff}{\"id\": 1, \"name\": \"a\"}\n\n{\"name\": null, \"id\": 2, \"tags\": [1, \"x\"]}\r\nnot json\n[1]\n{\"id\": true, \"n\": 1.50}\n";
        let (cols, rows, errors) = all(JsonSource::lines(text.as_bytes()).unwrap());
        assert_eq!(cols, ["id", "name", "tags", "n"]);
        assert_eq!(rows[0], [Some("1".into()), Some("a".into()), None, None]);
        assert_eq!(
            rows[1],
            [Some("2".into()), None, Some("[1, \"x\"]".into()), None]
        );
        assert_eq!(rows[2][0].as_deref(), Some("true"));
        assert_eq!(
            rows[2][3].as_deref(),
            Some("1.50"),
            "numbers keep their digits"
        );
        let big = "{\"n\": 123456789012345678901234567890.123}\n";
        let (_, rows, _) = all(JsonSource::lines(big.as_bytes()).unwrap());
        assert_eq!(
            rows[0][0].as_deref(),
            Some("123456789012345678901234567890.123")
        );
        let lines: Vec<_> = errors.iter().map(|e| (e.row, e.line)).collect();
        assert_eq!(lines, [(3, Some(4)), (4, Some(5))]);
    }

    #[test]
    fn json_arrays_stream_their_objects() {
        let text = " [ {\"a\": \"x\\ny\"} , {\"a\": 2, \"b\": {\"c\": 1}}\n]";
        let (cols, rows, _) = all(JsonSource::array(text.as_bytes()).unwrap());
        assert_eq!(cols, ["a", "b"]);
        assert_eq!(rows[0], [Some("x\ny".into()), None]);
        assert_eq!(rows[1], [Some("2".into()), Some("{\"c\": 1}".into())]);
        assert!(
            all(JsonSource::array("[]".as_bytes()).unwrap())
                .1
                .is_empty()
        );
        assert!(JsonSource::array("{\"a\": 1}".as_bytes()).is_err());
        assert!(JsonSource::array("[1, 2]".as_bytes()).is_err());
        assert!(JsonSource::array("[{\"a\": 1}".as_bytes()).is_err());
    }

    #[test]
    fn a_key_outside_the_sample_is_rejected() {
        let mut text = String::new();
        for i in 0..SAMPLE {
            text.push_str(&format!("{{\"a\": {i}}}\n"));
        }
        text.push_str("{\"a\": 1, \"late\": 2}\n");
        let (cols, rows, errors) = all(JsonSource::lines(text.as_bytes()).unwrap());
        assert_eq!(cols, ["a"]);
        assert_eq!(rows.len(), SAMPLE);
        assert!(errors[0].message.contains("\"late\""), "{}", errors[0]);
    }
}
