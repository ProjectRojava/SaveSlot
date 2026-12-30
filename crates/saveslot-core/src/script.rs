//! Splitting a SQL script of any size into statements as it is read (Phase 13h, RUN-7).
//!
//! The file arrives in chunks. [`ScriptSplitter`] keeps the text not yet split, runs the editor's
//! splitter over it, and hands out every statement except the last: the last may continue in the
//! next chunk (a string, comment, dollar quote or trigger body cut at the chunk's end). Statements
//! before it are final, because the splitter decides where a statement ends from the text up to
//! its `;` only. So the statements equal those of splitting the whole text at once (property
//! tested), while memory holds one statement plus a chunk.
//!
//! A statement longer than the buffer makes the buffer grow geometrically before the next split,
//! so a huge statement costs linear time, not one re-split per chunk.

use saveslot_sql::split_dialect_from;
pub use saveslot_sql::{Dialect as SqlDialect, MySqlSyntax};

use crate::EngineKind;

/// Text added before the buffer is split again, at least.
const MIN_SPLIT: usize = 256 * 1024;

/// One statement of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptStatement {
    pub text: String,
    /// 1-based line of the statement's first character in the file.
    pub line: u64,
    /// Upper-cased first keyword (`INSERT`, `COPY`, …); empty when it starts otherwise.
    pub first_keyword: String,
    /// A psql meta-command (`\set x 1`), which only psql can run.
    pub is_meta: bool,
    /// Bytes of the file read up to the end of this statement's region, for progress.
    pub end_byte: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScriptError {
    #[error("the file is not UTF-8 text (at byte {0})")]
    NotUtf8(u64),
}

/// The splitter's dialect for an engine, without a server to ask: MySQL and MariaDB are read in
/// their default mode (backslash escapes, `"` a string), version unknown.
pub fn sql_dialect(engine: EngineKind) -> SqlDialect {
    sql_dialect_for(engine, None, None)
}

/// The dialect of a connected server: a MySQL-family one follows the session's `sql_mode`
/// (`ANSI_QUOTES`, `NO_BACKSLASH_ESCAPES`) and version, which decide where strings and version
/// comments end. `version` is `major * 10000 + minor * 100 + patch`; `None` is unknown.
pub fn sql_dialect_for(
    engine: EngineKind,
    server: Option<&crate::MySqlServerInfo>,
    version: Option<u32>,
) -> SqlDialect {
    match engine {
        EngineKind::Cockroach => SqlDialect::CockroachDb,
        EngineKind::Sqlite => SqlDialect::Sqlite,
        EngineKind::MySql | EngineKind::MariaDb => SqlDialect::MySql(saveslot_sql::MySqlSyntax {
            mariadb: engine == EngineKind::MariaDb,
            ansi_quotes: server.is_some_and(crate::MySqlServerInfo::ansi_quotes),
            no_backslash_escapes: server.is_some_and(crate::MySqlServerInfo::no_backslash_escapes),
            version: version.unwrap_or(0),
        }),
        // DuckDB's grammar is close to PostgreSQL's; it gets its own dialect later in Phase 19.
        EngineKind::Postgres | EngineKind::DuckDb => SqlDialect::Postgres,
    }
}

pub struct ScriptSplitter {
    dialect: SqlDialect,
    /// Text read and not yet handed out.
    buf: String,
    /// The bytes of a character cut at the chunk's end.
    partial: Vec<u8>,
    /// File bytes before `buf`.
    consumed: u64,
    /// Line of `buf`'s first character.
    line: u64,
    /// Split again once `buf` is this long.
    next_split: usize,
    /// A UTF-8 byte-order mark is skipped once, at the start.
    started: bool,
    /// The MySQL `DELIMITER` in force where `buf` starts (`None` is `;`), carried across chunks:
    /// the command itself was handed out with the statements before it.
    delimiter: Option<String>,
}

impl ScriptSplitter {
    pub fn new(dialect: SqlDialect) -> Self {
        Self {
            dialect,
            buf: String::new(),
            partial: Vec::new(),
            consumed: 0,
            line: 1,
            next_split: MIN_SPLIT,
            started: false,
            delimiter: None,
        }
    }

    /// Add the next chunk of the file; returns the statements now complete.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<ScriptStatement>, ScriptError> {
        self.decode(bytes)?;
        if self.buf.len() < self.next_split {
            return Ok(Vec::new());
        }
        let out = self.split(false);
        self.next_split = (self.buf.len() * 2).max(MIN_SPLIT);
        Ok(out)
    }

    /// The end of the file: every statement left.
    pub fn finish(mut self) -> Result<Vec<ScriptStatement>, ScriptError> {
        if !self.partial.is_empty() {
            let at = self.consumed + self.buf.len() as u64;
            return Err(ScriptError::NotUtf8(at));
        }
        Ok(self.split(true))
    }

    fn decode(&mut self, bytes: &[u8]) -> Result<(), ScriptError> {
        let mut bytes = bytes;
        if !self.started && !bytes.is_empty() {
            self.started = true;
            if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
                // The mark counts as read but is not text.
                self.consumed += 3;
                bytes = rest;
            }
        }
        let joined;
        let input: &[u8] = if self.partial.is_empty() {
            bytes
        } else {
            let mut v = std::mem::take(&mut self.partial);
            v.extend_from_slice(bytes);
            joined = v;
            &joined
        };
        match std::str::from_utf8(input) {
            Ok(s) => self.buf.push_str(s),
            Err(e) => {
                let good = e.valid_up_to();
                // `valid_up_to` is a char boundary by definition.
                self.buf
                    .push_str(std::str::from_utf8(&input[..good]).unwrap_or_default());
                if e.error_len().is_some() {
                    let at = self.consumed + self.buf.len() as u64;
                    return Err(ScriptError::NotUtf8(at));
                }
                // An incomplete character at the end: wait for the rest.
                self.partial = input[good..].to_vec();
            }
        }
        Ok(())
    }

    /// Hand out the complete statements (all of them at the end of the file).
    fn split(&mut self, all: bool) -> Vec<ScriptStatement> {
        let spans = split_dialect_from(&self.buf, self.dialect, self.delimiter.as_deref());
        let keep = if all {
            spans.len()
        } else {
            spans.len().saturating_sub(1)
        };
        if keep == 0 {
            if all {
                self.buf.clear();
            }
            return Vec::new();
        }
        for s in &spans[..keep] {
            if let Some(d) = &s.delimiter {
                self.delimiter = (d != ";").then(|| d.clone());
            }
        }
        let mut out = Vec::with_capacity(keep);
        // Lines are counted incrementally from the buffer's start.
        let (mut line, mut counted) = (self.line, 0usize);
        for s in &spans[..keep] {
            line += newlines(&self.buf[counted..s.byte_range.start]);
            counted = s.byte_range.start;
            out.push(ScriptStatement {
                text: self.buf[s.byte_range.clone()].to_owned(),
                line,
                first_keyword: s.first_keyword.clone(),
                is_meta: s.is_meta,
                end_byte: self.consumed + s.region_end as u64,
            });
        }
        let cut = if all {
            self.buf.len()
        } else {
            spans[keep - 1].region_end
        };
        line += newlines(&self.buf[counted..cut]);
        self.line = line;
        self.consumed += cut as u64;
        self.buf.drain(..cut);
        out
    }
}

fn newlines(s: &str) -> u64 {
    s.bytes().filter(|b| *b == b'\n').count() as u64
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use saveslot_sql::split_dialect;

    use super::*;

    /// Statements (text, line) of splitting `text` in chunks of `size` bytes.
    fn chunked(text: &str, size: usize, dialect: SqlDialect) -> Vec<(String, u64)> {
        let mut sp = ScriptSplitter::new(dialect);
        // Split after every chunk, to exercise boundaries far more than real 256 KB chunks do.
        let mut out = Vec::new();
        for c in text.as_bytes().chunks(size.max(1)) {
            sp.next_split = 0;
            out.extend(sp.push(c).unwrap());
        }
        out.extend(sp.finish().unwrap());
        out.into_iter().map(|s| (s.text, s.line)).collect()
    }

    fn whole(text: &str, dialect: SqlDialect) -> Vec<(String, u64)> {
        split_dialect(text, dialect)
            .into_iter()
            .map(|s| {
                let line = 1 + newlines(&text[..s.byte_range.start]);
                (text[s.byte_range].to_owned(), line)
            })
            .collect()
    }

    const SCRIPT: &str = "-- header; with a semicolon\n\
        CREATE TABLE t (a text);\n\
        INSERT INTO t VALUES ('it''s; here'), ($$dollar; quoted$$);\n\
        /* block; comment */ SELECT 'é ü 日本';\n\
        CREATE FUNCTION f() RETURNS int AS $body$ BEGIN RETURN 1; END $body$ LANGUAGE plpgsql;\n\
        \\set x 1\n\
        SELECT \"odd;name\" FROM t\n";

    #[test]
    fn chunks_of_every_size_give_the_whole_text_statements() {
        let want = whole(SCRIPT, SqlDialect::Postgres);
        assert_eq!(want.len(), 6, "{want:#?}");
        for size in 1..SCRIPT.len() + 1 {
            assert_eq!(
                chunked(SCRIPT, size, SqlDialect::Postgres),
                want,
                "chunk {size}"
            );
        }
    }

    #[test]
    fn a_mysql_delimiter_holds_across_chunks_of_every_size() {
        let text = "USE d;\nDELIMITER $$\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND$$\n\
                    CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW SET NEW.a = 1; SELECT 3$$\n\
                    DELIMITER ;\nSELECT 4; SELECT 5;\n";
        let dialect = SqlDialect::MySql(Default::default());
        let want = whole(text, dialect);
        let non_meta: Vec<&str> = want.iter().map(|(t, _)| t.as_str()).collect();
        assert!(
            non_meta.contains(&"CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND"),
            "{want:#?}"
        );
        assert!(non_meta.contains(&"SELECT 5"), "{want:#?}");
        for size in 1..text.len() + 1 {
            assert_eq!(chunked(text, size, dialect), want, "chunk {size}");
        }
        let mut sp = ScriptSplitter::new(dialect);
        let mut all = sp.push(text.as_bytes()).unwrap();
        all.extend(sp.finish().unwrap());
        assert_eq!(
            all.iter().filter(|s| s.is_meta).count(),
            2,
            "the two DELIMITER lines are client commands"
        );
    }

    #[test]
    fn a_sqlite_trigger_body_is_one_statement_across_chunks() {
        let text = "CREATE TABLE a (x);\nCREATE TRIGGER tr AFTER INSERT ON a BEGIN \
                    INSERT INTO a VALUES (1); UPDATE a SET x = 2; END;\nSELECT 1;";
        let want = whole(text, SqlDialect::Sqlite);
        assert_eq!(want.len(), 3, "{want:#?}");
        for size in 1..text.len() + 1 {
            assert_eq!(
                chunked(text, size, SqlDialect::Sqlite),
                want,
                "chunk {size}"
            );
        }
    }

    #[test]
    fn progress_bytes_and_the_byte_order_mark() {
        let mut sp = ScriptSplitter::new(SqlDialect::Postgres);
        let text = "\u{feff}SELECT 1;\nSELECT 2;\n";
        let mut got = sp.push(text.as_bytes()).unwrap();
        got.extend(sp.finish().unwrap());
        assert_eq!(got[0].text, "SELECT 1");
        assert_eq!(got[0].end_byte, 3 + 9);
        assert_eq!(got[1].line, 2);
        // A region ends just past its `;`; the newline after it belongs to no statement.
        assert_eq!(got[1].end_byte, text.len() as u64 - 1);
    }

    #[test]
    fn invalid_utf8_is_reported_with_its_position() {
        let mut sp = ScriptSplitter::new(SqlDialect::Postgres);
        assert_eq!(sp.push(b"SELECT 1;\n\xff"), Err(ScriptError::NotUtf8(10)));
        let mut sp = ScriptSplitter::new(SqlDialect::Postgres);
        sp.push(b"SELECT '\xc3").unwrap();
        assert_eq!(
            sp.finish(),
            Err(ScriptError::NotUtf8(8)),
            "a cut character at the end"
        );
    }

    fn piece() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("SELECT 1".to_owned()),
            Just(";".to_owned()),
            Just(";\n".to_owned()),
            Just(" ".to_owned()),
            Just("\n".to_owned()),
            Just("'a;b'".to_owned()),
            Just("'it''s'".to_owned()),
            Just("E'x\\';y'".to_owned()),
            Just("$$ q; $$".to_owned()),
            Just("$t$ $$; $t$".to_owned()),
            Just("-- c; c\n".to_owned()),
            Just("/* b; /* nested */ ; */".to_owned()),
            Just("\"q;id\"".to_owned()),
            Just("é日".to_owned()),
            Just("\\set v 1\n".to_owned()),
            Just("BEGIN ATOMIC SELECT 1; END".to_owned()),
            Just("'unterminated".to_owned()),
            Just("$$unterminated".to_owned()),
            "[a-z0-9 ,()]{0,8}",
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]
        #[test]
        fn chunked_splitting_equals_whole_text_splitting(
            parts in prop::collection::vec(piece(), 0..24),
            size in 1usize..40,
        ) {
            let text: String = parts.concat();
            prop_assert_eq!(
                chunked(&text, size, SqlDialect::Postgres),
                whole(&text, SqlDialect::Postgres)
            );
        }
    }
}
