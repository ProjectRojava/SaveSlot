//! MySQL and MariaDB DDL (16h, ADR-083): the `CREATE`, `ALTER` and `DROP` statements of a dump or
//! a hand-written folder, with the spelling these servers use (backticks, `KEY`, `AUTO_INCREMENT`,
//! table options after the closing parenthesis) and routines wrapped in `DELIMITER`.
//!
//! Like the other readers it keeps text as written; the diff's normalisation (ADR-058) decides
//! what is a difference. Names a server would make up (`PRIMARY`, `t_ibfk_1`, `t_chk_1`) are made
//! up the same way here, so that the diff takes them for what they are.

use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, EventBody, GeneratedColumn, Index, MySqlTableOptions,
    ObjectKind, RoutineBody, TableBody,
};

use super::Reader;
use super::cursor::{Cursor, Parsed};

/// Where a column's type ends and its clauses begin.
const COLUMN_WORDS: [&str; 24] = [
    "constraint",
    "not",
    "null",
    "default",
    "primary",
    "unique",
    "key",
    "references",
    "check",
    "generated",
    "collate",
    "character",
    "charset",
    "as",
    "auto_increment",
    "comment",
    "on",
    "invisible",
    "visible",
    "virtual",
    "stored",
    "column_format",
    "storage",
    "srid",
];

fn at_clause(c: &Cursor<'_>) -> bool {
    COLUMN_WORDS.iter().any(|w| c.is(w))
}

/// The words that start a key inside `CREATE TABLE`, which a column never starts with.
fn is_key_item(item: &str, engine: EngineKind) -> bool {
    let first = Cursor::new(item, engine).upper();
    [
        "CONSTRAINT",
        "PRIMARY",
        "UNIQUE",
        "FOREIGN",
        "CHECK",
        "KEY",
        "INDEX",
        "FULLTEXT",
        "SPATIAL",
    ]
    .contains(&first.as_str())
}

/// A string literal's value, with the backslash escapes these servers read in their default mode.
pub(super) fn unescape(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            },
            other => out.push(other),
        }
    }
    out.replace("''", "'")
}

/// One key of an index: a column (with a prefix length), or an expression, and its order.
fn key_item(item: &str, engine: EngineKind) -> Parsed<IndexKey> {
    let mut c = Cursor::new(item, engine);
    let text = c.until(|c| c.is("asc") || c.is("desc"));
    let mut key = IndexKey::default();
    let mut inner = Cursor::new(text, engine);
    key.expr = match inner.name() {
        Ok(name) if inner.done() => name,
        _ => text.to_owned(),
    };
    if c.eat("desc") {
        key.descending = true;
    } else {
        c.eat("asc");
    }
    if !c.done() {
        return Err(format!("the index key {item:?} is not read"));
    }
    Ok(key)
}

fn key_list(c: &mut Cursor<'_>, engine: EngineKind) -> Parsed<Vec<IndexKey>> {
    c.list()?
        .into_iter()
        .map(|item| key_item(item, engine))
        .collect()
}

/// A key that is plain columns, in the order the table's constraint lists them.
fn plain_columns(keys: &[IndexKey]) -> Option<Vec<String>> {
    keys.iter()
        .all(|k| !k.descending && !k.expr.contains(['(', ' ', '`']))
        .then(|| keys.iter().map(|k| k.expr.clone()).collect())
}

/// `USING BTREE` and the like, which may stand before or after the key list.
fn using(c: &mut Cursor<'_>) -> Option<String> {
    c.eat("using").then(|| c.advance().to_ascii_uppercase())
}

/// The words after a key list that say nothing the model has.
fn key_options(c: &mut Cursor<'_>, index: &mut Option<&mut Index>) -> Parsed<()> {
    while !c.done() {
        if c.eat("using") {
            let method = c.advance().to_ascii_uppercase();
            if let Some(i) = index {
                i.method = method;
            }
        } else if c.eat("comment") {
            c.advance();
        } else if c.eat("visible") {
        } else if c.eat("invisible") {
            return Err("an invisible index is not part of the model".into());
        } else if c.eat("key_block_size") || c.eat("with parser") {
            c.eat("=");
            c.advance();
        } else {
            return Err(format!("the index option {:?} is not read", c.peek()));
        }
    }
    Ok(())
}

fn unused_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_owned();
    let mut n = 1;
    while taken(&name) {
        n += 1;
        name = format!("{base}_{n}");
    }
    name
}

impl Reader {
    /// After `CREATE`.
    pub(super) fn create_mysql(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        c.eat("or replace");
        if c.eat("temporary") {
            return Err("temporary objects are not part of a schema".into());
        }
        let (mut unique, mut method) = (false, None);
        // `ALGORITHM = …`, `DEFINER = user@host` and `SQL SECURITY …` sit before the noun; a word
        // after `=` is a value, whatever it spells.
        let mut value = false;
        let kind = loop {
            if c.done() {
                return Err("this CREATE is not read".into());
            }
            let word = c.upper();
            if !value
                && [
                    "TABLE",
                    "VIEW",
                    "INDEX",
                    "FUNCTION",
                    "PROCEDURE",
                    "TRIGGER",
                    "EVENT",
                    "SCHEMA",
                    "DATABASE",
                ]
                .contains(&word.as_str())
            {
                c.advance();
                break word;
            }
            match word.as_str() {
                "UNIQUE" if !value => unique = true,
                "FULLTEXT" | "SPATIAL" if !value => method = Some(word.clone()),
                _ => {}
            }
            value = c.advance() == "=";
        };
        match kind.as_str() {
            "TABLE" => self.mysql_table(c)?,
            "VIEW" => self.create_view(c, false)?,
            "INDEX" => self.mysql_index(c, text, unique, method)?,
            "FUNCTION" | "PROCEDURE" => self.mysql_routine(c, text, kind == "PROCEDURE")?,
            "TRIGGER" => self.create_trigger(c, text)?,
            "EVENT" => self.mysql_event(c, text)?,
            _ => {
                let if_not_exists = c.eat("if not exists");
                let name = c.name()?;
                if self.schemas.iter().any(|s| s.name == name)
                    && !if_not_exists
                    && name != self.default_schema
                {
                    return Err(format!("database {name} is defined twice"));
                }
                self.schema(Some(&name));
                // Character set, collation and encryption are not in the model.
            }
        }
        Ok(())
    }

    fn mysql_table(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        let if_not_exists = c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        let schema = self.resolved(schema.as_deref());
        if c.is("like") || c.is("as") || c.is("select") || c.peek() != "(" {
            return Err("a table made from another table or a query is not read".into());
        }
        let engine = self.engine;
        let elements = c.list()?;
        let mut body = TableBody::default();
        // Columns first: a key above them makes them `NOT NULL` all the same.
        for item in elements.iter().filter(|i| !is_key_item(i, engine)) {
            let mut item = Cursor::new(item, engine);
            self.mysql_column(&mut item, &name, &mut body)?;
        }
        for item in elements.iter().filter(|i| is_key_item(i, engine)) {
            self.mysql_key(&mut Cursor::new(item, engine), &name, &mut body)?;
        }
        let mut options = MySqlTableOptions::default();
        let (mut any, mut comment) = (false, None);
        while !c.done() {
            c.eat("default");
            let value = |c: &mut Cursor<'_>| {
                c.eat("=");
                c.advance().to_owned()
            };
            if c.eat("engine") {
                options.engine = value(c);
            } else if c.eat("character set") || c.eat("charset") {
                options.charset = value(c);
            } else if c.eat("collate") {
                options.collation = value(c);
            } else if c.eat("row_format") {
                options.row_format = value(c).to_ascii_lowercase();
            } else if c.eat("auto_increment") {
                options.auto_increment = value(c).parse().ok();
            } else if c.eat("comment") {
                c.eat("=");
                comment = Some(c.string()?);
            } else if c.is("partition") {
                return Err("a partitioned table is not read".into());
            } else if !c.eat(",") {
                return Err(format!("the table option {:?} is not read", c.peek()));
            }
            any = true;
        }
        if any {
            body.mysql = Some(options);
        }
        let id = self.add(
            Some(&schema),
            &name,
            ObjectKind::Table,
            "",
            Body::Table(body),
            if_not_exists,
        )?;
        if let Some(comment) = comment
            && let Some(o) = self
                .schema(Some(&schema))
                .objects
                .iter_mut()
                .find(|o| o.meta.id == id)
        {
            o.meta.comment = Some(comment).filter(|c| !c.is_empty());
        }
        Ok(())
    }

    /// One column definition, with its inline keys and checks.
    pub(super) fn mysql_column(
        &mut self,
        c: &mut Cursor<'_>,
        table: &str,
        body: &mut TableBody,
    ) -> Parsed<()> {
        let name = c.name()?;
        let type_name = if c.done() || at_clause(c) {
            return Err(format!("the column {name} has no type"));
        } else {
            c.until(at_clause).to_owned()
        };
        let mut column = Column {
            ordinal: u32::try_from(body.columns.len() + 1).unwrap_or(u32::MAX),
            unsigned: type_name.to_ascii_lowercase().contains("unsigned"),
            name: name.clone(),
            type_name,
            nullable: true,
            default: None,
            identity: None,
            generated: None,
            hidden: false,
            invisible: false,
            auto_increment: false,
            on_update: None,
            collation: None,
            comment: None,
        };
        let mut keys: Vec<(Option<String>, Constraint)> = Vec::new();
        let mut named = None;
        let blank = |kind| Constraint {
            name: String::new(),
            kind,
            columns: vec![name.clone()],
            definition: String::new(),
            foreign: None,
            deferrable: false,
            initially_deferred: false,
            validated: true,
            check_expr: None,
        };
        while !c.done() {
            match c.upper().as_str() {
                "CONSTRAINT" => {
                    c.advance();
                    named = Some(c.name()?);
                    continue;
                }
                "NOT" => {
                    c.expect("not null")?;
                    column.nullable = false;
                }
                "NULL" => {
                    c.advance();
                }
                "DEFAULT" => {
                    c.advance();
                    column.default = Some(c.until(at_clause).to_owned());
                }
                "AUTO_INCREMENT" => {
                    c.advance();
                    column.auto_increment = true;
                }
                "ON" => {
                    c.expect("on update")?;
                    column.on_update = Some(c.until(at_clause).to_owned());
                }
                "COMMENT" => {
                    c.advance();
                    column.comment = Some(c.string()?).filter(|s| !s.is_empty());
                }
                "COLLATE" => {
                    c.advance();
                    column.collation = Some(c.advance().to_owned());
                }
                "CHARACTER" | "CHARSET" => {
                    if !c.eat("character set") {
                        c.advance();
                    }
                    c.advance();
                }
                "INVISIBLE" => {
                    c.advance();
                    column.invisible = true;
                }
                "VISIBLE" => {
                    c.advance();
                }
                "GENERATED" => {
                    c.expect("generated always")?;
                    continue;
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
                    keys.push((None, blank(ConstraintKind::PrimaryKey)));
                }
                "KEY" => {
                    c.advance();
                    keys.push((None, blank(ConstraintKind::PrimaryKey)));
                }
                "UNIQUE" => {
                    c.advance();
                    c.eat("key");
                    keys.push((named.take(), blank(ConstraintKind::Unique)));
                }
                "CHECK" => {
                    c.advance();
                    let expression = c.parens()?.to_owned();
                    let mut con = blank(ConstraintKind::Check);
                    con.columns.clear();
                    con.definition = format!("CHECK ({expression})");
                    con.check_expr = Some(expression);
                    if c.eat("not enforced") {
                        con.validated = false;
                    } else {
                        c.eat("enforced");
                    }
                    keys.push((named.take(), con));
                }
                "REFERENCES" => {
                    return Err(
                        "the server ignores a REFERENCES clause inside a column definition: \
                         write FOREIGN KEY"
                            .into(),
                    );
                }
                other => return Err(format!("the column clause {other} is not read")),
            }
        }
        body.columns.push(column);
        for (name, con) in keys {
            self.push_constraint(table, body, name, con);
        }
        Ok(())
    }

    /// A key, index or constraint inside `CREATE TABLE` or after `ALTER TABLE … ADD`.
    pub(super) fn mysql_key(
        &mut self,
        c: &mut Cursor<'_>,
        table: &str,
        body: &mut TableBody,
    ) -> Parsed<()> {
        let engine = self.engine;
        let symbol = if c.eat("constraint") {
            if c.is("primary") || c.is("unique") || c.is("foreign") || c.is("check") {
                None
            } else {
                Some(c.name()?)
            }
        } else {
            None
        };
        let blank = |kind, columns| Constraint {
            name: String::new(),
            kind,
            columns,
            definition: String::new(),
            foreign: None,
            deferrable: false,
            initially_deferred: false,
            validated: true,
            check_expr: None,
        };
        match c.upper().as_str() {
            "PRIMARY" => {
                c.expect("primary key")?;
                using(c);
                let keys = key_list(c, engine)?;
                let columns = plain_columns(&keys).ok_or("a primary key of expressions")?;
                key_options(c, &mut None)?;
                let con = blank(ConstraintKind::PrimaryKey, columns);
                self.push_constraint(table, body, symbol, con);
            }
            "FOREIGN" => {
                c.expect("foreign key")?;
                // The name of the index the server makes for it is not the constraint's.
                if c.peek() != "(" {
                    c.name()?;
                }
                let columns = c.names()?;
                c.expect("references")?;
                let mut con = blank(ConstraintKind::ForeignKey, columns);
                self.references(c, &mut con)?;
                if !c.done() {
                    return Err(format!("the foreign key option {:?} is not read", c.peek()));
                }
                self.push_constraint(table, body, symbol, con);
            }
            "CHECK" => {
                c.advance();
                let expression = c.parens()?.to_owned();
                let mut con = blank(ConstraintKind::Check, Vec::new());
                con.definition = format!("CHECK ({expression})");
                con.check_expr = Some(expression);
                if c.eat("not enforced") {
                    con.validated = false;
                } else {
                    c.eat("enforced");
                }
                self.push_constraint(table, body, symbol, con);
            }
            _ => {
                let unique = c.eat("unique");
                let method = if c.eat("fulltext") {
                    Some("FULLTEXT")
                } else if c.eat("spatial") {
                    Some("SPATIAL")
                } else {
                    None
                };
                if !(c.eat("key") || c.eat("index")) && !unique && method.is_none() {
                    return Err(format!("the key {:?} is not read", c.peek()));
                }
                let mut name = symbol;
                if c.peek() != "(" && !c.is("using") {
                    name = Some(c.name()?);
                }
                let mut method = method.map(str::to_owned).or_else(|| using(c));
                let keys = key_list(c, engine)?;
                method = method.or_else(|| using(c));
                let mut index = Index {
                    name: String::new(),
                    keys,
                    include: Vec::new(),
                    unique,
                    primary: false,
                    method: method.clone().unwrap_or_else(|| "BTREE".into()),
                    predicate: None,
                    nulls_not_distinct: false,
                    hash_buckets: None,
                    definition: String::new(),
                };
                key_options(c, &mut Some(&mut index))?;
                // A plain unique key is the table's constraint; anything else is an index.
                if unique
                    && index.method == "BTREE"
                    && let Some(columns) = plain_columns(&index.keys)
                {
                    let con = blank(ConstraintKind::Unique, columns);
                    self.push_constraint(table, body, name, con);
                    return Ok(());
                }
                let first = index
                    .keys
                    .first()
                    .map_or_else(|| "functional_index".to_owned(), |k| k.expr.clone());
                index.name = name.unwrap_or_else(|| {
                    unused_name(&first, |n| {
                        body.indexes.iter().any(|i| i.name == n)
                            || body.constraints.iter().any(|c| c.name == n)
                    })
                });
                body.indexes.push(index);
            }
        }
        Ok(())
    }

    pub(super) fn mysql_index(
        &mut self,
        c: &mut Cursor<'_>,
        text: &str,
        unique: bool,
        method: Option<String>,
    ) -> Parsed<()> {
        let engine = self.engine;
        let if_not_exists = c.eat("if not exists");
        let name = c.name()?;
        let mut method = method.or_else(|| using(c));
        c.expect("on")?;
        let (schema, table) = c.qualified()?;
        let keys = key_list(c, engine)?;
        method = method.or_else(|| using(c));
        let mut index = Index {
            name,
            keys,
            include: Vec::new(),
            unique,
            primary: false,
            method: method.unwrap_or_else(|| "BTREE".into()),
            predicate: None,
            nulls_not_distinct: false,
            hash_buckets: None,
            definition: text.to_owned(),
        };
        // `ALGORITHM` and `LOCK` say how to build it, not what it is.
        while !c.done() {
            if c.eat("algorithm") || c.eat("lock") {
                c.eat("=");
                c.advance();
            } else {
                key_options(c, &mut Some(&mut index))?;
            }
        }
        let relation = self.relation(schema.as_deref(), &table)?;
        let id = relation.meta.id.clone();
        let Body::Table(t) = &mut relation.body else {
            return Err(format!("{table} cannot have an index"));
        };
        if t.indexes.iter().any(|i| i.name == index.name) {
            return if if_not_exists {
                Ok(())
            } else {
                Err(format!("index {} is defined twice", index.name))
            };
        }
        let name = index.name.clone();
        t.indexes.push(index);
        self.index_added(id, &name);
        Ok(())
    }

    /// The text of a routine as written, with what tells it apart from its siblings.
    fn mysql_routine(&mut self, c: &mut Cursor<'_>, text: &str, procedure: bool) -> Parsed<()> {
        let engine = self.engine;
        c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        let parameters = c
            .list()?
            .into_iter()
            .map(|p| {
                let mut p = Cursor::new(p, engine);
                let mode = ["in", "out", "inout"]
                    .into_iter()
                    .find(|m| p.eat(m))
                    .map(str::to_ascii_uppercase);
                let name = p.name()?;
                Ok((mode, name, p.rest().to_owned()))
            })
            .collect::<Parsed<Vec<_>>>()?;
        let mariadb = engine == EngineKind::MariaDb;
        let normal = |t: &str| crate::normalize::normalize_mysql_type(t, mariadb);
        let arguments = parameters
            .iter()
            .map(|(mode, name, type_name)| {
                let mut parts = Vec::new();
                if procedure {
                    parts.push(mode.clone().unwrap_or_else(|| "IN".into()));
                }
                parts.push(name.clone());
                parts.push(normal(type_name));
                parts.join(" ")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let argument_types = parameters
            .iter()
            .filter(|(mode, ..)| mode.as_deref() != Some("OUT"))
            .map(|(.., type_name)| normal(type_name))
            .collect::<Vec<_>>()
            .join(", ");
        let returns = if !procedure && c.eat("returns") {
            let stop = [
                "deterministic",
                "not",
                "language",
                "contains",
                "no",
                "reads",
                "modifies",
                "sql",
                "comment",
                "begin",
                "return",
                "charset",
                "character",
                "collate",
            ];
            Some(normal(c.until(|c| stop.iter().any(|w| c.is(w)))))
        } else {
            None
        };
        let body = Body::Routine(RoutineBody {
            arguments: format!("({arguments})"),
            argument_types: argument_types.clone(),
            returns,
            language: Some("SQL".into()),
            source: Some(text.to_owned()),
        });
        let kind = if procedure {
            ObjectKind::Procedure
        } else {
            ObjectKind::Function
        };
        self.add(schema.as_deref(), &name, kind, &argument_types, body, false)?;
        Ok(())
    }

    fn mysql_event(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        let if_not_exists = c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        c.expect("on schedule")?;
        let schedule = c.until(|c| {
            c.is("on") || c.is("enable") || c.is("disable") || c.is("comment") || c.is("do")
        });
        let mut status = "ENABLED";
        while !c.done() && !c.is("do") {
            if c.eat("disable") {
                status = if c.eat("on") {
                    c.advance();
                    "SLAVESIDE_DISABLED"
                } else {
                    "DISABLED"
                };
            } else {
                // A comment or whatever else sits before `DO` says nothing the model has.
                c.eat("comment");
                c.advance();
            }
        }
        let body = Body::Event(EventBody {
            schedule: schedule.to_owned(),
            status: status.to_owned(),
            definer: String::new(),
            source: Some(text.to_owned()),
        });
        self.add(
            schema.as_deref(),
            &name,
            ObjectKind::Event,
            "",
            body,
            if_not_exists,
        )?;
        Ok(())
    }

    /// One comma-separated action of `ALTER TABLE`.
    pub(super) fn mysql_action(
        &mut self,
        a: &mut Cursor<'_>,
        table: &str,
        body: &mut TableBody,
    ) -> Parsed<()> {
        if a.eat("add") {
            a.eat("column");
            a.eat("if not exists");
            let first = a.peek().to_owned();
            if is_key_item(&first, self.engine) {
                return self.mysql_key(a, table, body);
            }
            let mut column = Cursor::new(a.until(|c| c.is("first") || c.is("after")), self.engine);
            self.mysql_column(&mut column, table, body)?;
            // Where it goes is the table's column order, which the model has by position.
            if a.eat("first") {
                if let Some(added) = body.columns.pop() {
                    body.columns.insert(0, added);
                }
            } else if a.eat("after") {
                let after = a.name()?;
                let at = body
                    .columns
                    .iter()
                    .position(|c| c.name == after)
                    .ok_or_else(|| format!("{table} has no column {after}"))?;
                if let Some(added) = body.columns.pop() {
                    body.columns.insert(at + 1, added);
                }
            }
            for (n, column) in body.columns.iter_mut().enumerate() {
                column.ordinal = u32::try_from(n + 1).unwrap_or(u32::MAX);
            }
        } else if a.eat("drop") {
            if a.eat("primary key") {
                body.constraints
                    .retain(|c| c.kind != ConstraintKind::PrimaryKey);
            } else if a.eat("index") || a.eat("key") {
                let name = a.name()?;
                body.indexes.retain(|i| i.name != name);
                body.constraints
                    .retain(|c| !(c.kind == ConstraintKind::Unique && c.name == name));
            } else if a.eat("foreign key") || a.eat("check") || a.eat("constraint") {
                let name = a.name()?;
                body.constraints.retain(|c| c.name != name);
            } else {
                a.eat("column");
                let name = a.name()?;
                let before = body.columns.len();
                body.columns.retain(|c| c.name != name);
                if before == body.columns.len() {
                    return Err(format!("{table} has no column {name}"));
                }
                for (n, column) in body.columns.iter_mut().enumerate() {
                    column.ordinal = u32::try_from(n + 1).unwrap_or(u32::MAX);
                }
            }
        } else if a.eat("modify") {
            a.eat("column");
            let text = a.until(|c| c.is("first") || c.is("after"));
            let mut definition = Cursor::new(text, self.engine);
            let mut scratch = TableBody::default();
            self.mysql_column(&mut definition, table, &mut scratch)?;
            let Some(mut new) = scratch.columns.pop() else {
                return Err("the column is not read".into());
            };
            let old = body
                .columns
                .iter_mut()
                .find(|c| c.name == new.name)
                .ok_or_else(|| format!("{table} has no column {}", new.name))?;
            new.ordinal = old.ordinal;
            *old = new;
        } else {
            return Err(format!("ALTER TABLE … {} is not read", a.upper()));
        }
        a.done().then_some(()).ok_or_else(|| "unread text".into())
    }

    /// `USE db`: names without a database are in it from here on.
    pub(super) fn mysql_use(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        c.expect("use")?;
        let name = c.name()?;
        self.schema(Some(&name));
        self.default_schema = name;
        Ok(())
    }
}

/// The foreign key's actions when the statement says nothing: MariaDB reports `RESTRICT`, MySQL
/// `NO ACTION`, which are the same rule.
pub(super) fn default_action(engine: EngineKind) -> &'static str {
    if engine == EngineKind::MariaDb {
        "RESTRICT"
    } else {
        "NO ACTION"
    }
}
