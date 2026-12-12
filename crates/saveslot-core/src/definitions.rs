//! The parts of engine definition text that no catalog gives as data (Phase 14c): index keys,
//! SQLite's `CREATE TABLE` clauses, and what only CockroachDB's `SHOW CREATE` says. Input is text
//! an engine printed; anything not recognised is left out, never guessed. Pure.

use serde::{Deserialize, Serialize};

use crate::{parse_index_def, split_top_level};

/// One key of an index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexKey {
    /// A column name or an expression, as the engine writes it (quotes kept).
    pub expr: String,
    pub collation: Option<String>,
    pub opclass: Option<String>,
    pub descending: bool,
    /// `None` = the engine's default for the direction.
    pub nulls_first: Option<bool>,
}

/// What a `CREATE INDEX` statement says besides the table and name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexDefinition {
    pub keys: Vec<IndexKey>,
    pub include: Vec<String>,
    pub predicate: Option<String>,
    /// CockroachDB `USING HASH WITH (bucket_count=N)`.
    pub hash_buckets: Option<u32>,
    pub nulls_not_distinct: bool,
}

/// Whitespace-separated words, keeping quoted text and parenthesised groups whole. With
/// `split_parens`, a top-level `(` also starts a word, so `AS(x)` reads like `AS (x)`.
fn words(s: &str, split_parens: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let (mut depth, mut quote) = (0i32, None::<char>);
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '[' => quote = Some(']'),
            '(' => {
                if depth == 0 && split_parens && !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                depth += 1;
            }
            ')' => depth -= 1,
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// An identifier without its quotes.
pub fn unquote(name: &str) -> String {
    for (open, close) in [('"', '"'), ('`', '`'), ('[', ']')] {
        if let Some(inner) = name.strip_prefix(open).and_then(|n| n.strip_suffix(close)) {
            return inner.replace(&format!("{close}{close}"), &close.to_string());
        }
    }
    name.to_owned()
}

/// The inside of a `( … )` word.
fn inner(word: &str) -> Option<&str> {
    word.strip_prefix('(')?.strip_suffix(')').map(str::trim)
}

pub fn parse_index_key(text: &str) -> IndexKey {
    let mut w = words(text, false);
    let mut key = IndexKey::default();
    let last_is = |w: &[String], k: &str| w.last().is_some_and(|x| x.eq_ignore_ascii_case(k));
    if w.len() > 2 && w[w.len() - 2].eq_ignore_ascii_case("NULLS") {
        if last_is(&w, "FIRST") {
            key.nulls_first = Some(true);
        } else if last_is(&w, "LAST") {
            key.nulls_first = Some(false);
        }
        if key.nulls_first.is_some() {
            w.truncate(w.len() - 2);
        }
    }
    if w.len() > 1 && (last_is(&w, "ASC") || last_is(&w, "DESC")) {
        key.descending = last_is(&w, "DESC");
        w.pop();
    }
    let mut rest = w.into_iter();
    key.expr = rest.next().unwrap_or_default();
    while let Some(word) = rest.next() {
        if word.eq_ignore_ascii_case("COLLATE") {
            key.collation = rest.next().map(|c| unquote(&c));
        } else {
            key.opclass = Some(word);
        }
    }
    key
}

pub fn parse_index_definition(def: &str) -> IndexDefinition {
    let (keys, include, predicate) = parse_index_def(def);
    let upper = def.to_ascii_uppercase();
    let hash_buckets = upper.find("BUCKET_COUNT").and_then(|i| {
        def[i + "BUCKET_COUNT".len()..]
            .trim_start_matches([' ', '='])
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    IndexDefinition {
        keys: keys.iter().map(|k| parse_index_key(k)).collect(),
        include,
        predicate,
        hash_buckets,
        nulls_not_distinct: upper.contains(" NULLS NOT DISTINCT"),
    }
}

/// Clauses of one SQLite column that `PRAGMA table_xinfo` does not report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqliteColumn {
    pub name: String,
    /// `(expression, stored)`.
    pub generated: Option<(String, bool)>,
    pub collation: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqliteForeignKey {
    /// The `CONSTRAINT` name, when one was written; no pragma reports it.
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub deferrable: bool,
    pub initially_deferred: bool,
    pub match_full: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqliteTable {
    pub columns: Vec<SqliteColumn>,
    /// `(constraint name, expression)`.
    pub checks: Vec<(Option<String>, String)>,
    pub foreign_keys: Vec<SqliteForeignKey>,
    pub strict: bool,
    pub without_rowid: bool,
    pub autoincrement: bool,
}

/// `sql` without its comments.
fn without_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for t in crate::sql::tokenize(sql) {
        let text = &sql[t.range];
        if text.starts_with("--") || text.starts_with("/*") {
            out.push(' ');
        } else {
            out.push_str(text);
        }
    }
    out
}

/// `n` in `CONSTRAINT n <clause> …`.
fn constraint_name(words: &[String], clause: &str) -> Option<String> {
    words
        .windows(3)
        .find(|w| w[0].eq_ignore_ascii_case("CONSTRAINT") && w[2].eq_ignore_ascii_case(clause))
        .map(|w| unquote(&w[1]))
}

/// The clauses of a `CREATE TABLE` statement as SQLite stored it.
pub fn parse_sqlite_table(sql: &str) -> SqliteTable {
    let sql = without_comments(sql);
    let mut table = SqliteTable::default();
    let top = words(&sql, true);
    let Some(body_at) = top.iter().position(|w| w.starts_with('(')) else {
        return table;
    };
    let options = top[body_at + 1..].join(" ").to_ascii_uppercase();
    table.strict = options.contains("STRICT");
    table.without_rowid = options.contains("WITHOUT ROWID");
    for item in split_top_level(inner(&top[body_at]).unwrap_or_default()) {
        let w = words(&item, true);
        let is = |i: usize, k: &str| w.get(i).is_some_and(|x| x.eq_ignore_ascii_case(k));
        let constraint = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"]
            .iter()
            .any(|k| is(0, k));
        let mut column = SqliteColumn {
            name: w.first().map(|n| unquote(n)).unwrap_or_default(),
            ..Default::default()
        };
        let mut foreign: Option<SqliteForeignKey> = None;
        let mut name = None;
        for (i, word) in w.iter().enumerate() {
            let next = w.get(i + 1);
            match word.to_ascii_uppercase().as_str() {
                "CONSTRAINT" => name = next.map(|n| unquote(n)),
                "CHECK" => {
                    if let Some(e) = next.and_then(|n| inner(n)) {
                        table.checks.push((name.take(), e.to_owned()));
                    }
                }
                "AS" => {
                    if let Some(e) = next.and_then(|n| inner(n)) {
                        column.generated = Some((e.to_owned(), is(i + 2, "STORED")));
                    }
                }
                "COLLATE" if !constraint => column.collation = next.map(|n| unquote(n)),
                "AUTOINCREMENT" => table.autoincrement = true,
                "FOREIGN" => {
                    let columns = w
                        .get(i + 2)
                        .and_then(|n| inner(n))
                        .map(|l| split_top_level(l).iter().map(|c| unquote(c)).collect());
                    foreign = Some(SqliteForeignKey {
                        columns: columns.unwrap_or_default(),
                        ..Default::default()
                    });
                }
                "REFERENCES" if foreign.is_none() => {
                    foreign = Some(SqliteForeignKey {
                        columns: vec![column.name.clone()],
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
        if let Some(mut f) = foreign {
            f.name = constraint_name(&w, "FOREIGN").or_else(|| constraint_name(&w, "REFERENCES"));
            let text = w.join(" ").to_ascii_uppercase();
            f.deferrable = text.contains("DEFERRABLE") && !text.contains("NOT DEFERRABLE");
            f.initially_deferred = f.deferrable && text.contains("INITIALLY DEFERRED");
            f.match_full = text.contains("MATCH FULL");
            table.foreign_keys.push(f);
        }
        if !constraint {
            table.columns.push(column);
        }
    }
    table
}

/// What one statement of CockroachDB's `SHOW CREATE` adds to the catalogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrdbCreate {
    /// Column families of a table (only listed when there is more than the default one).
    Table {
        schema: String,
        name: String,
        families: Vec<(String, Vec<String>)>,
    },
    /// The catalogs report every sequence as `int8` with cache 1.
    Sequence {
        schema: String,
        name: String,
        data_type: Option<String>,
        cache: Option<i64>,
    },
}

fn qualified(word: &str) -> Option<(String, String)> {
    let (schema, name) = word.split_once('.')?;
    Some((unquote(schema), unquote(name)))
}

pub fn parse_crdb_create(statement: &str) -> Option<CrdbCreate> {
    let w = words(statement.trim().trim_end_matches(';'), true);
    let kind = w.get(1)?.to_ascii_uppercase();
    let (schema, name) = qualified(w.get(2)?)?;
    let after = |k: &str| {
        let i = w.iter().position(|x| x.eq_ignore_ascii_case(k))?;
        w.get(i + 1)
    };
    match kind.as_str() {
        "TABLE" => {
            let families = split_top_level(inner(w.get(3)?)?)
                .iter()
                .filter_map(|item| {
                    let f = words(item, true);
                    if !f.first()?.eq_ignore_ascii_case("FAMILY") {
                        return None;
                    }
                    let columns = split_top_level(inner(f.get(2)?)?);
                    Some((unquote(&f[1]), columns.iter().map(|c| unquote(c)).collect()))
                })
                .collect();
            Some(CrdbCreate::Table {
                schema,
                name,
                families,
            })
        }
        "SEQUENCE" => Some(CrdbCreate::Sequence {
            schema,
            name,
            data_type: after("AS").map(|t| t.to_ascii_lowercase()),
            cache: after("CACHE").and_then(|c| c.parse().ok()),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_definitions_give_their_keys_and_options() {
        let d = parse_index_definition(
            "CREATE UNIQUE INDEX i1 ON s.t USING btree (lower(name) DESC NULLS LAST, a NULLS FIRST, b COLLATE \"C\" text_pattern_ops) INCLUDE (c) NULLS NOT DISTINCT WHERE (a > 0)",
        );
        assert_eq!(d.keys.len(), 3);
        assert_eq!(d.keys[0].expr, "lower(name)");
        assert!(d.keys[0].descending);
        assert_eq!(d.keys[0].nulls_first, Some(false));
        assert_eq!(d.keys[1].nulls_first, Some(true));
        assert_eq!(d.keys[2].collation.as_deref(), Some("C"));
        assert_eq!(d.keys[2].opclass.as_deref(), Some("text_pattern_ops"));
        assert_eq!(d.include, ["c"]);
        assert_eq!(d.predicate.as_deref(), Some("a > 0"));
        assert!(d.nulls_not_distinct);
        let hash = parse_index_definition(
            "CREATE INDEX h ON s.t USING btree (b ASC) USING HASH WITH (bucket_count=8)",
        );
        assert_eq!(
            (hash.hash_buckets, hash.keys[0].expr.as_str()),
            (Some(8), "b")
        );
    }

    #[test]
    fn sqlite_table_clauses_are_read_through_comments_and_quotes() {
        let t = parse_sqlite_table(
            "CREATE TABLE \"t\" (\n id INTEGER PRIMARY KEY AUTOINCREMENT, -- CHECK (no)\n name TEXT COLLATE NOCASE CHECK (name <> ')'),\n g INT GENERATED ALWAYS AS (id * 2) STORED,\n v INT AS(id + 1),\n p INT REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED,\n CONSTRAINT c2 CHECK (g > 0),\n FOREIGN KEY (g, v) REFERENCES other(a, b) MATCH FULL\n) STRICT, WITHOUT ROWID",
        );
        assert!(t.strict && t.without_rowid && t.autoincrement);
        assert_eq!(t.columns.len(), 5);
        assert_eq!(t.columns[1].collation.as_deref(), Some("NOCASE"));
        assert_eq!(t.columns[2].generated, Some(("id * 2".into(), true)));
        assert_eq!(t.columns[3].generated, Some(("id + 1".into(), false)));
        assert_eq!(t.checks[0], (None, "name <> ')'".into()));
        assert_eq!(t.checks[1], (Some("c2".into()), "g > 0".into()));
        assert_eq!(t.foreign_keys[0].columns, ["p"]);
        assert!(t.foreign_keys[0].initially_deferred);
        assert_eq!(t.foreign_keys[1].columns, ["g", "v"]);
        assert_eq!(t.foreign_keys[1].name, None);
        assert_eq!(
            parse_sqlite_table("CREATE TABLE t (a, CONSTRAINT fk FOREIGN KEY (a) REFERENCES p)")
                .foreign_keys[0]
                .name
                .as_deref(),
            Some("fk")
        );
        assert!(t.foreign_keys[1].match_full && !t.foreign_keys[1].deferrable);
    }

    #[test]
    fn show_create_gives_families_and_sequence_details() {
        assert_eq!(
            parse_crdb_create(
                "CREATE TABLE s.fam (\n\tid INT8 NOT NULL,\n\tx INT8 NULL,\n\tFAMILY f1 (id, x)\n) WITH (schema_locked = true);"
            ),
            Some(CrdbCreate::Table {
                schema: "s".into(),
                name: "fam".into(),
                families: vec![("f1".into(), vec!["id".into(), "x".into()])],
            })
        );
        assert_eq!(
            parse_crdb_create(
                "CREATE SEQUENCE s.s1 AS INT4 MINVALUE 1 MAXVALUE 1000 INCREMENT 2 START 5 PER NODE CACHE 3;"
            ),
            Some(CrdbCreate::Sequence {
                schema: "s".into(),
                name: "s1".into(),
                data_type: Some("int4".into()),
                cache: Some(3),
            })
        );
    }
}
