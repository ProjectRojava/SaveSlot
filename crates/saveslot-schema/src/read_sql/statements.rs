//! Every statement but `CREATE TABLE`.

use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Attribute, Body, DomainBody, GenericBody, Grant, Index, ObjectKind, RoutineBody, SequenceBody,
    TriggerBody, TypeBody, TypeShape, ViewBody,
};

use super::Reader;
use super::cursor::{Cursor, Parsed, split_list};
use super::table::sequence_options;
use crate::names::same;

/// Words that start a type of more than one word, after which a second word is part of it.
const LONG_TYPES: [&str; 6] = [
    "double",
    "character",
    "timestamp",
    "time",
    "bit",
    "national",
];

/// The type of one routine argument, when it is an input.
fn input_type(argument: &str, engine: EngineKind) -> Option<String> {
    let mut c = Cursor::new(argument, engine);
    if c.eat("out") {
        return None;
    }
    let _ = c.eat("inout") || c.eat("in") || c.eat("variadic");
    let text = c.until(|c| c.is("default") || c.peek() == "=");
    let mut words = text.split_whitespace();
    let first = words.next()?;
    let named = words.next().is_some() && !LONG_TYPES.iter().any(|t| first.eq_ignore_ascii_case(t));
    Some(if named {
        text[first.len()..].trim_start().to_owned()
    } else {
        text.to_owned()
    })
}

fn argument_types(arguments: &str, engine: EngineKind) -> String {
    split_list(arguments, engine)
        .into_iter()
        .filter_map(|a| input_type(a, engine))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The privileges a routine or type has before anyone grants or revokes.
fn built_in_grant(privilege: &str) -> Grant {
    Grant {
        grantee: "PUBLIC".into(),
        privilege: privilege.into(),
        grantable: false,
        column: None,
    }
}

impl Reader {
    fn with_grant(&mut self, schema: Option<&str>, id: &saveslot_model::ObjectId, privilege: &str) {
        if self.server()
            && let Some(o) = self
                .schema(schema)
                .objects
                .iter_mut()
                .find(|o| o.meta.id == *id)
            && o.meta.grants.is_empty()
        {
            o.meta.grants.push(built_in_grant(privilege));
        }
    }

    pub(super) fn create(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        c.expect("create")?;
        if self.engine.is_mysql_family() {
            return self.create_mysql(c, text);
        }
        c.eat("or replace");
        if c.eat("temp") || c.eat("temporary") {
            return Err("temporary objects are not part of a schema".into());
        }
        let unlogged = c.eat("unlogged");
        let unique = c.eat("unique");
        let materialized = c.eat("materialized");
        c.eat("constraint");
        let kind = c.upper();
        c.advance();
        match kind.as_str() {
            "SCHEMA" => {
                let if_not_exists = c.eat("if not exists");
                let name = c.name()?;
                let exists = self.schemas.iter().any(|s| s.name == name);
                if exists && !if_not_exists && name != self.default_schema {
                    return Err(format!("schema {name} is defined twice"));
                }
                let schema = self.schema(Some(&name));
                if c.eat("authorization") {
                    schema.owner = Some(c.name()?);
                }
            }
            "TABLE" => self.create_table(c, unlogged)?,
            "INDEX" => self.create_index(c, text, unique)?,
            "VIEW" => self.create_view(c, materialized)?,
            "SEQUENCE" => {
                let if_not_exists = c.eat("if not exists");
                let (schema, name) = c.qualified()?;
                let (options, owned) = sequence_options(c, "bigint")?;
                self.add(
                    schema.as_deref(),
                    &name,
                    ObjectKind::Sequence,
                    "",
                    Body::Sequence(SequenceBody {
                        options,
                        owned_by: None,
                    }),
                    if_not_exists,
                )?;
                if let Some(owned) = owned {
                    self.owned_by(schema.as_deref(), &name, &owned)?;
                }
            }
            "TYPE" => self.create_type(c, text)?,
            "DOMAIN" => self.create_domain(c, text)?,
            "EXTENSION" => {
                let if_not_exists = c.eat("if not exists");
                let name = c.name()?;
                c.eat("with");
                let mut schema = None;
                let mut attrs = Vec::new();
                while !c.done() {
                    if c.eat("schema") {
                        schema = Some(c.name()?);
                    } else if c.eat("version") {
                        let version = c.advance().trim_matches(['\'', '"']).to_owned();
                        attrs.push(("version".to_owned(), version));
                    } else if !c.eat("cascade") {
                        return Err(format!("the extension option {:?} is not read", c.peek()));
                    }
                }
                let body = Body::Generic(GenericBody {
                    attrs,
                    source: None,
                });
                self.add(
                    schema.as_deref(),
                    &name,
                    ObjectKind::Extension,
                    "",
                    body,
                    if_not_exists,
                )?;
            }
            "FUNCTION" | "PROCEDURE" => self.create_routine(c, text, kind == "PROCEDURE")?,
            "TRIGGER" => self.create_trigger(c, text)?,
            "RULE" | "POLICY" => {
                let name = c.name()?;
                // `ON table`, or `AS ON event TO table`.
                let link = if kind == "RULE" { "to" } else { "on" };
                while !c.done() && !c.is(link) {
                    c.advance();
                }
                c.expect(link)?;
                let (schema, table) = c.qualified()?;
                self.relation(schema.as_deref(), &table)?;
                let body = Body::Generic(GenericBody {
                    attrs: vec![("table".into(), table.clone())],
                    source: Some(text.to_owned()),
                });
                let object_kind = if kind == "RULE" {
                    ObjectKind::Rule
                } else {
                    ObjectKind::Policy
                };
                self.add(schema.as_deref(), &name, object_kind, &table, body, false)?;
            }
            other => return Err(format!("CREATE {other} is not read")),
        }
        Ok(())
    }

    fn create_index(&mut self, c: &mut Cursor<'_>, text: &str, unique: bool) -> Parsed<()> {
        c.eat("concurrently");
        let if_not_exists = c.eat("if not exists");
        let mut name = None;
        let mut index_schema = None;
        if !c.is("on") {
            let (schema, n) = c.qualified()?;
            index_schema = schema;
            name = Some(n);
        }
        c.expect("on")?;
        c.eat("only");
        let (schema, table) = c.qualified()?;
        // SQLite puts the schema before the index, not before the table.
        let schema = schema.or(index_schema);
        let method = if c.eat("using") {
            c.advance().to_ascii_lowercase()
        } else {
            "btree".into()
        };
        let engine = self.engine;
        let keys = c
            .list()?
            .into_iter()
            .map(|item| index_key(item, engine))
            .collect::<Parsed<Vec<_>>>()?;
        let mut index = Index {
            name: name.unwrap_or_else(|| {
                let columns: Vec<&str> = keys.iter().map(|k| k.expr.as_str()).collect();
                format!("{table}_{}_idx", columns.join("_"))
            }),
            keys,
            include: Vec::new(),
            unique,
            primary: false,
            method,
            predicate: None,
            nulls_not_distinct: false,
            hash_buckets: None,
            definition: text.to_owned(),
        };
        while !c.done() {
            if c.eat("include") || c.eat("storing") {
                index.include = c.names()?;
            } else if c.eat("nulls not distinct") {
                index.nulls_not_distinct = true;
            } else if c.eat("with") {
                c.parens()?;
            } else if c.eat("tablespace") {
                c.advance();
            } else if c.eat("where") {
                index.predicate = Some(c.rest().to_owned());
            } else {
                return Err(format!("the index option {:?} is not read", c.peek()));
            }
        }
        let relation = self.relation(schema.as_deref(), &table)?;
        let id = relation.meta.id.clone();
        let indexes = match &mut relation.body {
            Body::Table(t) => &mut t.indexes,
            Body::View(v) => &mut v.indexes,
            _ => return Err(format!("{table} cannot have an index")),
        };
        if indexes.iter().any(|i| i.name == index.name) {
            return if if_not_exists {
                Ok(())
            } else {
                Err(format!("index {} is defined twice", index.name))
            };
        }
        let name = index.name.clone();
        indexes.push(index);
        self.index_added(id, &name);
        Ok(())
    }

    pub(super) fn create_view(&mut self, c: &mut Cursor<'_>, materialized: bool) -> Parsed<()> {
        let if_not_exists = c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        let mut body = ViewBody::default();
        if c.peek() == "(" {
            c.parens()?;
            return Err("a view with its own column list is not read".into());
        }
        while c.eat("with") {
            for option in c.list()? {
                let option: String = option.split_whitespace().collect();
                match option.split_once('=') {
                    Some(("security_barrier", v)) => body.security_barrier = v == "true",
                    Some(("check_option", v)) => {
                        body.check_option = Some(v.trim_matches('\'').to_owned());
                    }
                    _ => body.storage.push(option),
                }
            }
        }
        if c.eat("tablespace") {
            body.tablespace = Some(c.name()?);
        }
        c.expect("as")?;
        let mut query = c.rest().trim_end();
        let lower = query.to_ascii_lowercase();
        for (suffix, check) in [
            (" with local check option", Some("local")),
            (" with cascaded check option", Some("cascaded")),
            (" with check option", Some("cascaded")),
            (" with no data", None),
            (" with data", None),
        ] {
            if lower.ends_with(suffix) {
                query = query[..query.len() - suffix.len()].trim_end();
                if let Some(check) = check {
                    body.check_option = Some(check.to_owned());
                }
                break;
            }
        }
        body.definition = Some(query.to_owned());
        let kind = if materialized {
            ObjectKind::MaterializedView
        } else {
            ObjectKind::View
        };
        self.add(
            schema.as_deref(),
            &name,
            kind,
            "",
            Body::View(body),
            if_not_exists,
        )?;
        Ok(())
    }

    fn create_type(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        let (schema, name) = c.qualified()?;
        c.expect("as")?;
        let engine = self.engine;
        let shape = if c.eat("enum") {
            let labels = c
                .list()?
                .into_iter()
                .map(|l| Cursor::new(l, engine).string())
                .collect::<Parsed<Vec<_>>>()?;
            TypeShape::Enum(labels)
        } else if c.eat("range") {
            let mut subtype = None;
            for option in c.list()? {
                let mut o = Cursor::new(option, engine);
                if o.eat("subtype") {
                    o.expect("=")?;
                    subtype = Some(o.rest().to_owned());
                } else {
                    return Err("range types with more than a subtype are not read".into());
                }
            }
            TypeShape::Range {
                subtype: subtype.ok_or("a range type needs a subtype")?,
            }
        } else {
            let attributes = c
                .list()?
                .into_iter()
                .map(|a| {
                    let mut a = Cursor::new(a, engine);
                    Ok(Attribute {
                        name: a.name()?,
                        type_name: self.type_name(a.rest()),
                    })
                })
                .collect::<Parsed<Vec<_>>>()?;
            TypeShape::Composite(attributes)
        };
        let body = Body::Type(TypeBody {
            shape,
            source: Some(text.to_owned()),
        });
        let id = self.add(schema.as_deref(), &name, ObjectKind::Type, "", body, false)?;
        self.with_grant(schema.as_deref(), &id, "USAGE");
        Ok(())
    }

    fn create_domain(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        let (schema, name) = c.qualified()?;
        c.eat("as");
        let clause = |c: &Cursor<'_>| {
            ["default", "not", "null", "check", "constraint", "collate"]
                .iter()
                .any(|w| c.is(w))
        };
        let mut body = DomainBody {
            base_type: self.type_name(c.until(clause)),
            source: Some(text.to_owned()),
            ..DomainBody::default()
        };
        let mut named = None;
        while !c.done() {
            if c.eat("default") {
                body.default = Some(c.until(clause).to_owned());
            } else if c.eat("not null") {
                body.not_null = true;
            } else if c.eat("null") {
            } else if c.eat("collate") {
                c.qualified()?;
            } else if c.eat("constraint") {
                named = Some(c.name()?);
            } else if c.eat("check") {
                let expression = c.parens()?;
                let check = named
                    .take()
                    .unwrap_or_else(|| format!("{name}_check{}", body.checks.len()));
                body.checks.push((check, format!("CHECK ({expression})")));
            } else {
                return Err(format!("the domain clause {:?} is not read", c.peek()));
            }
        }
        let body = Body::Domain(body);
        let id = self.add(
            schema.as_deref(),
            &name,
            ObjectKind::Domain,
            "",
            body,
            false,
        )?;
        self.with_grant(schema.as_deref(), &id, "USAGE");
        Ok(())
    }

    fn create_routine(&mut self, c: &mut Cursor<'_>, text: &str, procedure: bool) -> Parsed<()> {
        c.eat("if not exists");
        let (schema, name) = c.qualified()?;
        let arguments = c.parens()?;
        let types = argument_types(arguments, self.engine);
        let mut returns = None;
        let mut language = None;
        while !c.done() {
            if c.eat("returns") && !c.is("null") {
                let clauses = [
                    "language",
                    "as",
                    "immutable",
                    "stable",
                    "volatile",
                    "strict",
                    "security",
                    "leakproof",
                    "parallel",
                    "cost",
                    "rows",
                    "set",
                    "window",
                    "called",
                    "returns",
                    "external",
                    "support",
                    "not",
                    "begin",
                    "return",
                ];
                returns = Some(c.until(|c| clauses.iter().any(|w| c.is(w))).to_owned());
            } else if c.eat("language") {
                language = Some(c.advance().trim_matches('\'').to_ascii_lowercase());
            } else {
                c.advance();
            }
        }
        let body = Body::Routine(RoutineBody {
            arguments: format!("({arguments})"),
            argument_types: types.clone(),
            returns,
            language,
            source: Some(text.to_owned()),
        });
        let kind = if procedure {
            ObjectKind::Procedure
        } else {
            ObjectKind::Function
        };
        let id = self.add(schema.as_deref(), &name, kind, &types, body, false)?;
        self.with_grant(schema.as_deref(), &id, "EXECUTE");
        Ok(())
    }

    pub(super) fn create_trigger(&mut self, c: &mut Cursor<'_>, text: &str) -> Parsed<()> {
        c.eat("if not exists");
        let (own_schema, name) = c.qualified()?;
        let timing = if c.eat("before") {
            "BEFORE"
        } else if c.eat("instead of") {
            "INSTEAD OF"
        } else {
            c.eat("after");
            "AFTER"
        };
        let mut events = Vec::new();
        while !c.done() && !c.is("on") {
            let word = c.upper();
            if ["INSERT", "UPDATE", "DELETE", "TRUNCATE"].contains(&word.as_str()) {
                events.push(word);
            }
            c.advance();
        }
        c.expect("on")?;
        let (schema, table) = c.qualified()?;
        let schema = schema.or(own_schema);
        // SQLite finds the table in any case. The trigger belongs to the one there is.
        let relation = self.relation(schema.as_deref(), &table)?;
        let table = relation.meta.name.clone();
        let body = Body::Trigger(TriggerBody {
            table: (self.resolved(schema.as_deref()), table.clone()),
            timing: timing.into(),
            events,
            enabled: true,
            definition: Some(text.to_owned()),
        });
        self.add(
            schema.as_deref(),
            &name,
            ObjectKind::Trigger,
            &table,
            body,
            false,
        )?;
        Ok(())
    }

    fn owned_by(&mut self, schema: Option<&str>, sequence: &str, owner: &str) -> Parsed<()> {
        if owner.eq_ignore_ascii_case("none") {
            return Ok(());
        }
        let mut c = Cursor::new(owner, self.engine);
        let mut parts = vec![c.name()?];
        while c.eat(".") {
            parts.push(c.name()?);
        }
        let (column, table) = match (parts.pop(), parts.pop()) {
            (Some(column), Some(table)) => (column, table),
            _ => return Err("OWNED BY needs a table and a column".into()),
        };
        let owner_schema = self.resolved(parts.pop().as_deref().or(schema));
        let target = self
            .schema(schema)
            .objects
            .iter_mut()
            .find(|o| o.meta.kind == ObjectKind::Sequence && o.meta.name == sequence)
            .ok_or_else(|| format!("no sequence named {sequence}"))?;
        if let Body::Sequence(q) = &mut target.body {
            q.owned_by = Some((owner_schema, table, column));
        }
        Ok(())
    }

    pub(super) fn alter(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        c.expect("alter")?;
        let materialized = c.eat("materialized");
        let kind = c.upper();
        c.advance();
        c.eat("if exists");
        c.eat("only");
        let (schema, name) = c.qualified()?;
        let arguments = if matches!(kind.as_str(), "FUNCTION" | "PROCEDURE") && c.peek() == "(" {
            Some(argument_types(c.parens()?, self.engine))
        } else {
            None
        };
        if c.eat("owner to") {
            let owner = c.name()?;
            if kind == "SCHEMA" {
                self.schema(Some(&name)).owner = Some(owner);
            } else {
                let o = self.named(schema.as_deref(), &kind, &name, arguments.as_deref())?;
                o.meta.owner = Some(owner);
            }
            return c.done().then_some(()).ok_or_else(|| "unread text".into());
        }
        match kind.as_str() {
            "SEQUENCE" if c.eat("owned by") => {
                let owner = c.rest().to_owned();
                self.owned_by(schema.as_deref(), &name, &owner)
            }
            "TABLE" if !materialized => self.alter_table(c, schema.as_deref(), &name),
            _ => Err(format!("this ALTER {kind} is not read")),
        }
    }

    fn alter_table(&mut self, c: &mut Cursor<'_>, schema: Option<&str>, name: &str) -> Parsed<()> {
        let schema_name = self.resolved(schema);
        let engine = self.engine;
        // As it was created: the names of its constraints are made of it.
        let name = &self.relation(schema, name)?.meta.name.clone();
        let actions = split_list(c.rest(), engine);
        for action in actions {
            let mut a = Cursor::new(action, engine);
            let relation = self.relation(schema, name)?;
            let Body::Table(table) = &mut relation.body else {
                return Err(format!("{name} is not a table"));
            };
            let mut body = std::mem::take(table);
            let id = relation.meta.id.clone();
            let had: Vec<String> = body.indexes.iter().map(|i| i.name.clone()).collect();
            let done = if self.engine.is_mysql_family() {
                self.mysql_action(&mut a, name, &mut body)
            } else {
                self.table_action(&mut a, &schema_name, name, &mut body)
            };
            for index in body.indexes.iter().filter(|i| !had.contains(&i.name)) {
                self.index_added(id.clone(), &index.name);
            }
            // Put back whatever happened.
            if let Body::Table(t) = &mut self.relation(schema, name)?.body {
                *t = body;
            }
            done?;
        }
        Ok(())
    }

    fn table_action(
        &mut self,
        a: &mut Cursor<'_>,
        schema: &str,
        table: &str,
        body: &mut saveslot_model::TableBody,
    ) -> Parsed<()> {
        if a.eat("enable row level security") {
            body.row_security = true;
        } else if a.eat("force row level security") {
            body.force_row_security = true;
        } else if a.eat("add column") {
            a.eat("if not exists");
            self.column(a, schema, table, body)?;
        } else if a.eat("add") {
            return self.table_constraint(a, table, body);
        } else if a.eat("alter column") || a.eat("alter") {
            let name = a.name()?;
            let column = body
                .columns
                .iter_mut()
                .find(|c| c.name == name)
                .ok_or_else(|| format!("{table} has no column {name}"))?;
            if a.eat("set default") {
                column.default = Some(a.rest().to_owned());
            } else if a.eat("set not null") {
                column.nullable = false;
            } else if a.eat("drop default") {
                column.default = None;
            } else if a.eat("drop not null") {
                column.nullable = true;
            } else {
                return Err("this change of a column is not read".into());
            }
        } else {
            return Err(format!("ALTER TABLE … {} is not read", a.upper()));
        }
        a.done().then_some(()).ok_or_else(|| "unread text".into())
    }

    /// An object by what a statement calls it.
    fn named(
        &mut self,
        schema: Option<&str>,
        kind: &str,
        name: &str,
        arguments: Option<&str>,
    ) -> Parsed<&mut saveslot_model::Object> {
        let wanted: &[ObjectKind] = match kind {
            "TABLE" | "VIEW" => &[
                ObjectKind::Table,
                ObjectKind::PartitionedTable,
                ObjectKind::View,
                ObjectKind::MaterializedView,
                ObjectKind::Sequence,
            ],
            "SEQUENCE" => &[ObjectKind::Sequence],
            "TYPE" => &[ObjectKind::Type, ObjectKind::Domain],
            "DOMAIN" => &[ObjectKind::Domain],
            "FUNCTION" => &[ObjectKind::Function],
            "PROCEDURE" => &[ObjectKind::Procedure],
            _ => return Err(format!("{kind} is not read here")),
        };
        let engine = self.engine;
        self.schema(schema)
            .objects
            .iter_mut()
            .find(|o| {
                wanted.contains(&o.meta.kind)
                    && same(engine, &o.meta.name, name)
                    && arguments.is_none_or(
                        |a| matches!(&o.body, Body::Routine(r) if r.argument_types == a),
                    )
            })
            .ok_or_else(|| format!("no {} named {name}", kind.to_lowercase()))
    }

    pub(super) fn drop_statement(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        c.expect("drop")?;
        let materialized = c.eat("materialized");
        let kind = c.upper();
        c.advance();
        c.eat("concurrently");
        let if_exists = c.eat("if exists");
        let (schema, name) = c.qualified()?;
        if kind == "INDEX" && self.engine.is_mysql_family() {
            c.expect("on")?;
            let (table_schema, table) = c.qualified()?;
            let relation = self.relation(table_schema.as_deref().or(schema.as_deref()), &table)?;
            if let Body::Table(t) = &mut relation.body {
                let before = t.indexes.len();
                t.indexes.retain(|i| i.name != name);
                if before == t.indexes.len() && !if_exists {
                    return Err(format!("{table} has no index {name}"));
                }
            }
            return Ok(());
        }
        if kind == "SCHEMA" || (kind == "DATABASE" && self.engine.is_mysql_family()) {
            self.schemas.retain(|s| s.name != name);
            self.schema(None);
            return Ok(());
        }
        let wanted = match kind.as_str() {
            "TABLE" => vec![ObjectKind::Table, ObjectKind::PartitionedTable],
            "VIEW" if materialized => vec![ObjectKind::MaterializedView],
            "VIEW" => vec![ObjectKind::View],
            "SEQUENCE" => vec![ObjectKind::Sequence],
            "TYPE" => vec![ObjectKind::Type],
            "DOMAIN" => vec![ObjectKind::Domain],
            "FUNCTION" => vec![ObjectKind::Function],
            "PROCEDURE" => vec![ObjectKind::Procedure],
            "TRIGGER" if self.engine.is_mysql_family() => vec![ObjectKind::Trigger],
            "EVENT" if self.engine.is_mysql_family() => vec![ObjectKind::Event],
            _ => return Err(format!("DROP {kind} is not read")),
        };
        let engine = self.engine;
        let objects = &mut self.schema(schema.as_deref()).objects;
        let before = objects.len();
        objects.retain(|o| !(wanted.contains(&o.meta.kind) && same(engine, &o.meta.name, &name)));
        if before == objects.len() && !if_exists {
            return Err(format!("nothing named {name} to drop"));
        }
        Ok(())
    }

    pub(super) fn comment(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        c.expect("comment on")?;
        let materialized = c.eat("materialized");
        let kind = c.upper();
        c.advance();
        let mut parts = vec![c.name()?];
        while c.eat(".") {
            parts.push(c.name()?);
        }
        let arguments = if c.peek() == "(" {
            Some(argument_types(c.parens()?, self.engine))
        } else {
            None
        };
        let on = if c.eat("on") {
            Some(c.qualified()?)
        } else {
            None
        };
        c.expect("is")?;
        let comment = if c.eat("null") {
            None
        } else {
            Some(c.string()?)
        };
        let name = parts.pop().ok_or("a comment needs a name")?;
        match kind.as_str() {
            "COLUMN" => {
                let table = parts.pop().ok_or("a column needs its table")?;
                let relation = self.relation(parts.pop().as_deref(), &table)?;
                let columns = match &mut relation.body {
                    Body::Table(t) => &mut t.columns,
                    Body::View(v) => &mut v.columns,
                    _ => return Err(format!("{table} has no columns")),
                };
                let column = columns
                    .iter_mut()
                    .find(|c| c.name == name)
                    .ok_or_else(|| format!("{table} has no column {name}"))?;
                column.comment = comment;
            }
            "TRIGGER" => {
                let (schema, table) = on.ok_or("a trigger comment needs its table")?;
                let engine = self.engine;
                let found = self
                    .schema(schema.as_deref())
                    .objects
                    .iter_mut()
                    .find(|o| {
                        same(engine, &o.meta.name, &name)
                            && matches!(&o.body, Body::Trigger(t) if same(engine, &t.table.1, &table))
                    })
                    .ok_or_else(|| format!("no trigger named {name}"))?;
                found.meta.comment = comment;
            }
            "SCHEMA" => return Err("comments on schemas are not read".into()),
            _ => {
                let kind = if materialized { "VIEW" } else { kind.as_str() };
                let o = self.named(parts.pop().as_deref(), kind, &name, arguments.as_deref())?;
                o.meta.comment = comment;
            }
        }
        Ok(())
    }

    /// `GRANT` and `REVOKE` on an object or a schema.
    pub(super) fn grant(&mut self, c: &mut Cursor<'_>) -> Parsed<()> {
        let revoke = c.upper() == "REVOKE";
        c.advance();
        let only_option = c.eat("grant option for");
        let mut privileges: Vec<(String, Option<String>)> = Vec::new();
        while !c.done() && !c.is("on") {
            let mut privilege = c.advance().to_ascii_uppercase();
            if privilege == "ALL" {
                c.eat("privileges");
                privilege = "ALL".into();
            }
            if c.peek() == "(" {
                for column in c.names()? {
                    privileges.push((privilege.clone(), Some(column)));
                }
            } else {
                privileges.push((privilege, None));
            }
            c.eat(",");
        }
        if !c.eat("on") {
            return Err("granting a role to a role is not part of a schema".into());
        }
        let mut kind = c.upper();
        if [
            "TABLE",
            "SEQUENCE",
            "SCHEMA",
            "TYPE",
            "DOMAIN",
            "FUNCTION",
            "PROCEDURE",
        ]
        .contains(&kind.as_str())
        {
            c.advance();
        } else {
            kind = "TABLE".into();
        }
        let (schema, name) = c.qualified()?;
        let arguments = if c.peek() == "(" {
            Some(argument_types(c.parens()?, self.engine))
        } else {
            None
        };
        c.expect(if revoke { "from" } else { "to" })?;
        let mut roles = Vec::new();
        loop {
            let public = c.is("public");
            let role = c.name()?;
            roles.push(if public { "PUBLIC".to_owned() } else { role });
            if !c.eat(",") {
                break;
            }
        }
        let grantable = c.eat("with grant option");
        let _ = c.eat("cascade") || c.eat("restrict");
        if !c.done() {
            return Err("unread text".into());
        }
        let all: &[&str] = match kind.as_str() {
            "TABLE" => &[
                "DELETE",
                "INSERT",
                "REFERENCES",
                "SELECT",
                "TRIGGER",
                "TRUNCATE",
                "UPDATE",
            ],
            "SEQUENCE" => &["SELECT", "UPDATE", "USAGE"],
            "SCHEMA" => &["CREATE", "USAGE"],
            "TYPE" | "DOMAIN" => &["USAGE"],
            _ => &["EXECUTE"],
        };
        let privileges: Vec<(String, Option<String>)> = privileges
            .into_iter()
            .flat_map(|(p, column)| {
                if p == "ALL" {
                    all.iter()
                        .map(|p| ((*p).to_owned(), column.clone()))
                        .collect()
                } else {
                    vec![(p, column)]
                }
            })
            .collect();
        let grants = if kind == "SCHEMA" {
            &mut self.schema(Some(&name)).grants
        } else {
            &mut self
                .named(schema.as_deref(), &kind, &name, arguments.as_deref())?
                .meta
                .grants
        };
        for role in &roles {
            for (privilege, column) in &privileges {
                let same = |g: &Grant| {
                    g.grantee == *role && g.privilege == *privilege && g.column == *column
                };
                if revoke {
                    if only_option {
                        grants
                            .iter_mut()
                            .filter(|g| same(g))
                            .for_each(|g| g.grantable = false);
                    } else {
                        grants.retain(|g| !same(g));
                    }
                } else {
                    grants.retain(|g| !same(g));
                    grants.push(Grant {
                        grantee: role.clone(),
                        privilege: privilege.clone(),
                        grantable,
                        column: column.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// One key of an index: a column or expression, its collation, operator class and order.
fn index_key(item: &str, engine: EngineKind) -> Parsed<IndexKey> {
    let mut c = Cursor::new(item, engine);
    let mut key = IndexKey::default();
    let ends = |c: &Cursor<'_>| ["collate", "asc", "desc", "nulls"].iter().any(|w| c.is(w));
    let expression = c.until(ends);
    let mut inner = Cursor::new(expression, engine);
    key.expr = match inner.name() {
        Ok(name) if inner.done() => name,
        _ => expression.to_owned(),
    };
    while !c.done() {
        if c.eat("collate") {
            key.collation = Some(c.qualified()?.1);
        } else if c.eat("asc") {
        } else if c.eat("desc") {
            key.descending = true;
        } else if c.eat("nulls first") {
            key.nulls_first = Some(true);
        } else if c.eat("nulls last") {
            key.nulls_first = Some(false);
        } else {
            return Err(format!("the index key {item:?} is not read"));
        }
    }
    Ok(key)
}
