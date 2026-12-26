//! `CREATE TABLE`, and the columns and constraints it and `ALTER TABLE` share.

use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, ForeignRef, GeneratedColumn, Identity, Index,
    ObjectKind, Partition, SequenceBody, SequenceOptions, TableBody,
};

use super::Reader;
use super::cursor::{Cursor, Parsed};

/// Words that end a column's type or default.
const COLUMN_CLAUSES: [&str; 11] = [
    "constraint",
    "not",
    "null",
    "default",
    "primary",
    "unique",
    "references",
    "check",
    "generated",
    "collate",
    "as",
];

fn at_clause(c: &Cursor<'_>) -> bool {
    COLUMN_CLAUSES.iter().any(|w| c.is(w)) || c.is("autoincrement")
}

fn blank(name: String, kind: ConstraintKind, columns: Vec<String>) -> Constraint {
    Constraint {
        name,
        kind,
        columns,
        definition: String::new(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }
}

fn unique_index(name: String, method: &str, keys: Vec<IndexKey>, primary: bool) -> Index {
    Index {
        name,
        keys,
        include: Vec::new(),
        unique: true,
        primary,
        method: method.to_owned(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

/// Names of key columns written as an index or constraint key list.
pub(super) fn key_columns(c: &mut Cursor<'_>, engine: EngineKind) -> Parsed<Vec<String>> {
    c.list()?
        .into_iter()
        .map(|item| Cursor::new(item, engine).name())
        .collect()
}

/// The name the server gives a constraint that has none.
fn default_name(
    engine: EngineKind,
    table: &str,
    kind: ConstraintKind,
    columns: &[String],
    taken: &[Constraint],
) -> String {
    if engine.is_mysql_family() {
        let of_kind = taken.iter().filter(|c| c.kind == kind).count() + 1;
        return match kind {
            ConstraintKind::PrimaryKey => "PRIMARY".to_owned(),
            ConstraintKind::ForeignKey => format!("{table}_ibfk_{of_kind}"),
            ConstraintKind::Check if engine == EngineKind::MariaDb => {
                format!("CONSTRAINT_{of_kind}")
            }
            ConstraintKind::Check => format!("{table}_chk_{of_kind}"),
            // The server names a key after its first column.
            _ => {
                let first = columns.first().cloned().unwrap_or_default();
                let mut name = first.clone();
                let mut n = 1;
                while taken.iter().any(|c| c.name == name) {
                    n += 1;
                    name = format!("{first}_{n}");
                }
                name
            }
        };
    }
    let base = match kind {
        ConstraintKind::PrimaryKey => return format!("{table}_pkey"),
        ConstraintKind::Unique => format!("{table}_{}_key", columns.join("_")),
        ConstraintKind::ForeignKey => format!("{table}_{}_fkey", columns.join("_")),
        ConstraintKind::Exclusion => format!("{table}_{}_excl", columns.join("_")),
        // `_check` and a number is a name the diff takes as made up.
        ConstraintKind::Check => format!("{table}_check"),
    };
    let mut name = base.clone();
    let mut n = 0;
    while taken.iter().any(|c| c.name == name) {
        n += 1;
        name = format!("{base}{n}");
    }
    name
}

impl Reader {
    pub(super) fn references(&self, c: &mut Cursor<'_>, con: &mut Constraint) -> Parsed<()> {
        let (schema, table) = c.qualified()?;
        let columns = if c.peek() == "(" {
            c.names()?
        } else {
            Vec::new()
        };
        let mut foreign = ForeignRef {
            schema: self.resolved(schema.as_deref()),
            table,
            columns,
            on_update: super::mysql::default_action(self.engine).into(),
            on_delete: super::mysql::default_action(self.engine).into(),
            match_full: false,
        };
        loop {
            if c.eat("match") {
                foreign.match_full = c.advance().eq_ignore_ascii_case("full");
            } else if c.eat("on delete") || c.is("on") {
                // `on delete` was eaten above, else this is `on update`.
                let update = c.eat("on update");
                let action = action(c)?;
                if update {
                    foreign.on_update = action;
                } else {
                    foreign.on_delete = action;
                }
            } else {
                break;
            }
        }
        con.foreign = Some(foreign);
        Ok(())
    }

    fn timing(c: &mut Cursor<'_>, con: &mut Constraint) {
        loop {
            if c.eat("not deferrable") || c.eat("initially immediate") {
            } else if c.eat("deferrable") {
                con.deferrable = true;
            } else if c.eat("initially deferred") {
                con.deferrable = true;
                con.initially_deferred = true;
            } else if c.eat("not valid") {
                con.validated = false;
            } else {
                break;
            }
        }
    }

    /// A table constraint, adding it to `table`.
    pub(super) fn table_constraint(
        &self,
        c: &mut Cursor<'_>,
        table: &str,
        body: &mut TableBody,
    ) -> Parsed<()> {
        let name = if c.eat("constraint") {
            Some(c.name()?)
        } else {
            None
        };
        let mut con = match c.upper().as_str() {
            "PRIMARY" => {
                c.expect("primary key")?;
                blank(
                    String::new(),
                    ConstraintKind::PrimaryKey,
                    key_columns(c, self.engine)?,
                )
            }
            "UNIQUE" => {
                c.advance();
                c.eat("nulls not distinct");
                blank(
                    String::new(),
                    ConstraintKind::Unique,
                    key_columns(c, self.engine)?,
                )
            }
            "FOREIGN" => {
                c.expect("foreign key")?;
                let mut con = blank(String::new(), ConstraintKind::ForeignKey, c.names()?);
                c.expect("references")?;
                self.references(c, &mut con)?;
                con
            }
            "CHECK" => {
                c.advance();
                let expression = c.parens()?;
                c.eat("no inherit");
                let mut con = blank(String::new(), ConstraintKind::Check, Vec::new());
                con.check_expr = Some(expression.to_owned());
                con.definition = format!("CHECK ({expression})");
                con
            }
            "EXCLUDE" => {
                let text = c.until(|c| c.is("deferrable") || c.is("initially") || c.is("not"));
                let mut con = blank(String::new(), ConstraintKind::Exclusion, Vec::new());
                con.definition = text.to_owned();
                con
            }
            other => return Err(format!("the constraint {other} is not read")),
        };
        if c.eat("using index tablespace") {
            c.advance();
        }
        Self::timing(c, &mut con);
        self.push_constraint(table, body, name, con);
        Ok(())
    }

    pub(super) fn push_constraint(
        &self,
        table: &str,
        body: &mut TableBody,
        name: Option<String>,
        mut con: Constraint,
    ) {
        con.name = name.unwrap_or_else(|| {
            default_name(
                self.engine,
                table,
                con.kind,
                &con.columns,
                &body.constraints,
            )
        });
        if con.kind == ConstraintKind::PrimaryKey {
            for column in &mut body.columns {
                // SQLite's may hold NULL: the model has what is declared.
                if self.engine != EngineKind::Sqlite && con.columns.contains(&column.name) {
                    column.nullable = false;
                }
            }
        }
        // CockroachDB's and the MySQL family's unique constraints are unique indexes, and the diff
        // compares them so.
        if con.kind == ConstraintKind::Unique
            && (self.engine == EngineKind::Cockroach || self.engine.is_mysql_family())
        {
            let method = if self.engine.is_mysql_family() {
                "BTREE"
            } else {
                "btree"
            };
            let key = |c: &String| IndexKey {
                expr: c.clone(),
                ..IndexKey::default()
            };
            let keys = con.columns.iter().map(key).collect();
            body.indexes
                .push(unique_index(con.name.clone(), method, keys, false));
        }
        body.constraints.push(con);
    }

    /// A type as the engine takes it. In CockroachDB `integer` has eight bytes, while the model
    /// has the name the server reports, which is that of four.
    pub(super) fn type_name(&self, written: &str) -> String {
        let known = |t: &str| t.eq_ignore_ascii_case("int") || t.eq_ignore_ascii_case("integer");
        if self.engine == EngineKind::Cockroach {
            // `t[]`, `t[3]`, `t ARRAY` and `t ARRAY[3]`; the length means nothing, and the server
            // takes no array of arrays.
            let words = written.trim_end();
            let bare = words
                .strip_suffix(']')
                .and_then(|w| w.rsplit_once('['))
                .filter(|(_, length)| length.trim().chars().all(|c| c.is_ascii_digit()))
                .map_or(words, |(item, _)| item.trim_end());
            let item = bare
                .rsplit_once(char::is_whitespace)
                .filter(|(_, last)| last.eq_ignore_ascii_case("array"))
                .map_or(bare, |(item, _)| item.trim_end());
            if known(item) {
                let array = if item.len() < words.len() { "[]" } else { "" };
                return format!("bigint{array}");
            }
        }
        written.to_owned()
    }

    /// One column definition, with its inline constraints.
    pub(super) fn column(
        &mut self,
        c: &mut Cursor<'_>,
        schema: &str,
        table: &str,
        body: &mut TableBody,
    ) -> Parsed<()> {
        let name = c.name()?;
        let type_name = if c.done() || at_clause(c) {
            String::new()
        } else {
            self.type_name(c.until(at_clause))
        };
        let mut column = Column {
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: u32::try_from(body.columns.len() + 1).unwrap_or(u32::MAX),
            name: name.clone(),
            type_name,
            nullable: true,
            default: None,
            identity: None,
            generated: None,
            hidden: false,
            collation: None,
            comment: None,
        };
        let serial = match column.type_name.to_ascii_lowercase().as_str() {
            "serial" | "serial4" => Some("integer"),
            "bigserial" | "serial8" => Some("bigint"),
            "smallserial" | "serial2" => Some("smallint"),
            _ => None,
        };
        let mut constraints = Vec::new();
        let mut named = None;
        while !c.done() {
            match c.upper().as_str() {
                "CONSTRAINT" => {
                    c.advance();
                    named = Some(c.name()?);
                    continue;
                }
                "NOT" => {
                    if c.eat("not null") {
                        column.nullable = false;
                    } else if !c.eat("not visible") {
                        return Err("expected NOT NULL".into());
                    }
                }
                "NULL" => {
                    c.advance();
                }
                "COLLATE" => {
                    c.advance();
                    let (_, collation) = c.qualified()?;
                    column.collation = Some(collation);
                }
                "DEFAULT" => {
                    c.advance();
                    column.default = Some(c.until(at_clause).to_owned());
                }
                "GENERATED" => {
                    c.advance();
                    let always = if c.eat("always") {
                        true
                    } else {
                        c.expect("by default")?;
                        false
                    };
                    c.expect("as")?;
                    if c.eat("identity") {
                        let sequence = if c.peek() == "(" {
                            let mut options = Cursor::new(c.parens()?, EngineKind::Postgres);
                            Some(sequence_options(&mut options, &column.type_name)?.0)
                        } else {
                            None
                        };
                        column.identity = Some(Identity { always, sequence });
                        column.nullable = false;
                    } else {
                        let expr = c.parens()?.to_owned();
                        let stored = c.eat("stored") || !c.eat("virtual");
                        column.generated = Some(GeneratedColumn { expr, stored });
                    }
                }
                "AS" => {
                    c.advance();
                    let expr = c.parens()?.to_owned();
                    let stored = c.eat("stored");
                    c.eat("virtual");
                    column.generated = Some(GeneratedColumn { expr, stored });
                }
                "PRIMARY" => {
                    c.expect("primary key")?;
                    c.eat("asc");
                    let integer = column.type_name.eq_ignore_ascii_case("integer");
                    if c.eat("desc") && integer && self.engine == EngineKind::Sqlite {
                        // Not the rowid: the database has an index for it, which says so.
                        body.indexes.push(unique_index(
                            format!("sqlite_autoindex_{table}_1"),
                            "btree",
                            vec![IndexKey {
                                expr: name.clone(),
                                descending: true,
                                ..IndexKey::default()
                            }],
                            true,
                        ));
                    }
                    let con = blank(
                        String::new(),
                        ConstraintKind::PrimaryKey,
                        vec![name.clone()],
                    );
                    constraints.push((named.take(), con));
                }
                "AUTOINCREMENT" => {
                    c.advance();
                    body.autoincrement = true;
                }
                "UNIQUE" => {
                    c.advance();
                    let con = blank(String::new(), ConstraintKind::Unique, vec![name.clone()]);
                    constraints.push((named.take(), con));
                }
                "REFERENCES" => {
                    c.advance();
                    let mut con = blank(
                        String::new(),
                        ConstraintKind::ForeignKey,
                        vec![name.clone()],
                    );
                    self.references(c, &mut con)?;
                    Self::timing(c, &mut con);
                    constraints.push((named.take(), con));
                }
                "CHECK" => {
                    c.advance();
                    let expression = c.parens()?;
                    let mut con = blank(String::new(), ConstraintKind::Check, vec![name.clone()]);
                    con.check_expr = Some(expression.to_owned());
                    con.definition = format!("CHECK ({expression})");
                    constraints.push((named.take(), con));
                }
                other => return Err(format!("the column clause {other} is not read")),
            }
        }
        if let Some(int) = serial {
            column.type_name = int.to_owned();
            column.nullable = false;
            if self.engine == EngineKind::Cockroach {
                // Whatever its size was asked to be: the values are row ids.
                column.type_name = "bigint".to_owned();
                column.default = Some("unique_rowid()".into());
            } else {
                let sequence = format!("{table}_{name}_seq");
                column.default = Some(format!("nextval('{schema}.{sequence}'::regclass)"));
                self.add(
                    Some(schema),
                    &sequence,
                    ObjectKind::Sequence,
                    "",
                    Body::Sequence(SequenceBody {
                        options: sequence_options(&mut Cursor::new("", EngineKind::Postgres), int)?
                            .0,
                        owned_by: Some((schema.to_owned(), table.to_owned(), name.clone())),
                    }),
                    false,
                )?;
            }
        }
        body.columns.push(column);
        for (name, con) in constraints {
            self.push_constraint(table, body, name, con);
        }
        Ok(())
    }

    /// From after `CREATE [UNLOGGED] TABLE`.
    pub(super) fn create_table(&mut self, c: &mut Cursor<'_>, unlogged: bool) -> Parsed<()> {
        let if_not_exists = c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        let schema = self.resolved(schema.as_deref());
        let mut body = TableBody {
            unlogged,
            ..TableBody::default()
        };
        let mut kind = ObjectKind::Table;
        if c.eat("partition of") {
            let (parent_schema, parent) = c.qualified()?;
            let parent_schema = self.resolved(parent_schema.as_deref());
            let found = self.relation(Some(&parent_schema), &parent)?;
            if let Body::Table(t) = &mut found.body {
                body.columns = t.columns.clone();
                t.partition
                    .get_or_insert_default()
                    .children
                    .push((schema.clone(), name.clone()));
            }
            if c.peek() == "(" {
                return Err("a partition with its own column list is not read".into());
            }
            let bound = c.until(|c| c.is("partition") || c.is("with") || c.is("tablespace"));
            body.partition = Some(Partition {
                parent: Some((parent_schema, parent)),
                bound: Some(bound.to_owned()),
                ..Partition::default()
            });
        } else {
            let engine = self.engine;
            let elements = c.list()?;
            // Columns first: a key above them makes them `NOT NULL` all the same.
            let is_constraint = |item: &str| {
                let first = Cursor::new(item, engine).upper();
                [
                    "CONSTRAINT",
                    "PRIMARY",
                    "UNIQUE",
                    "FOREIGN",
                    "CHECK",
                    "EXCLUDE",
                ]
                .contains(&first.as_str())
            };
            for item in elements.iter().filter(|i| !is_constraint(i)) {
                let mut item = Cursor::new(item, engine);
                if item.is("like") || item.is("index") || item.is("family") {
                    return Err(format!("{} inside a table is not read", item.upper()));
                }
                self.column(&mut item, &schema, &name, &mut body)?;
            }
            for item in elements.iter().filter(|i| is_constraint(i)) {
                self.table_constraint(&mut Cursor::new(item, engine), &name, &mut body)?;
            }
        }
        while !c.done() {
            if c.eat("partition by") {
                let strategy = c.advance().to_ascii_lowercase();
                let key = c.parens()?;
                let partition = body.partition.get_or_insert_default();
                partition.strategy = Some(strategy);
                partition.key = Some(format!("({key})"));
                kind = ObjectKind::PartitionedTable;
            } else if c.eat("with") {
                body.storage = c
                    .list()?
                    .into_iter()
                    .map(|o| o.split_whitespace().collect::<String>())
                    .collect();
            } else if c.eat("tablespace") {
                body.tablespace = Some(c.name()?);
            } else if c.eat("strict") {
                body.strict = true;
            } else if c.eat("without rowid") {
                body.without_rowid = true;
            } else if !c.eat(",") {
                return Err(format!("the table option {:?} is not read", c.peek()));
            }
        }
        self.add(
            Some(&schema),
            &name,
            kind,
            "",
            Body::Table(body),
            if_not_exists,
        )?;
        Ok(())
    }
}

/// `CASCADE`, `SET NULL`, …, as the model writes them.
fn action(c: &mut Cursor<'_>) -> Parsed<String> {
    for words in [
        "no action",
        "set null",
        "set default",
        "cascade",
        "restrict",
    ] {
        if c.eat(words) {
            return Ok(words.to_ascii_uppercase());
        }
    }
    Err(format!("expected a referential action at {:?}", c.peek()))
}

/// A sequence's options, with the engine's defaults for what is not said; and `OWNED BY`.
pub(super) fn sequence_options(
    c: &mut Cursor<'_>,
    data_type: &str,
) -> Parsed<(SequenceOptions, Option<String>)> {
    let mut data_type = data_type.to_ascii_lowercase();
    let (mut start, mut increment, mut min, mut max, mut cache) = (None, 1i64, None, None, 1i64);
    let mut cycle = false;
    let mut owned = None;
    let number = |c: &mut Cursor<'_>| -> Parsed<i64> {
        let negative = c.eat("-");
        let digits = c.advance();
        let text = if negative {
            format!("-{digits}")
        } else {
            digits.to_owned()
        };
        text.parse()
            .map_err(|_| format!("expected a number at {digits:?}"))
    };
    while !c.done() {
        if c.eat("as") {
            data_type = c.advance().to_ascii_lowercase();
        } else if c.eat("increment") {
            c.eat("by");
            increment = number(c)?;
        } else if c.eat("minvalue") {
            min = Some(number(c)?);
        } else if c.eat("maxvalue") {
            max = Some(number(c)?);
        } else if c.eat("start") {
            c.eat("with");
            start = Some(number(c)?);
        } else if c.eat("cache") {
            cache = number(c)?;
        } else if c.eat("cycle") {
            cycle = true;
        } else if c.eat("no cycle") || c.eat("no minvalue") || c.eat("no maxvalue") {
        } else if c.eat("owned by") {
            owned = Some(c.rest().to_owned());
        } else {
            return Err(format!("the sequence option {:?} is not read", c.peek()));
        }
    }
    let data_type = match data_type.as_str() {
        "" | "int8" => "bigint".to_owned(),
        "int" | "int4" => "integer".to_owned(),
        "int2" => "smallint".to_owned(),
        _ => data_type,
    };
    let (low, high) = match data_type.as_str() {
        "smallint" => (i64::from(i16::MIN), i64::from(i16::MAX)),
        "integer" => (i64::from(i32::MIN), i64::from(i32::MAX)),
        _ => (i64::MIN, i64::MAX),
    };
    let min = min.unwrap_or(if increment > 0 { 1 } else { low });
    let max = max.unwrap_or(if increment > 0 { high } else { -1 });
    let options = SequenceOptions {
        data_type,
        start: start.unwrap_or(if increment > 0 { min } else { max }),
        increment,
        min,
        max,
        cache,
        cycle,
    };
    Ok((options, owned))
}
