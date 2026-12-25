//! Names as the engine compares them. SQLite keeps each name as it was typed and compares it
//! without case, so a trigger can be `ON T` of a table `t`. MySQL and MariaDB do that for columns.
//! Everything else here compares names as they are written, so [`aligned`] spells every reference
//! like what it refers to before anything is compared.

use std::borrow::Cow;
use std::collections::HashMap;

use saveslot_core::EngineKind;
use saveslot_model::{
    Body, Column, Constraint, DatabaseModel, Index, Object, SchemaModel, TableBody,
};

use crate::diff::{AlterOp, Change, ChangeKind, Side, Subject};

/// Columns by schema and table.
type Tables<'a> = HashMap<(&'a str, &'a str), &'a Vec<Column>>;

/// Whether two names of tables, views or triggers are one to `engine`.
pub(crate) fn same(engine: EngineKind, a: &str, b: &str) -> bool {
    a == b || engine == EngineKind::Sqlite && a.eq_ignore_ascii_case(b)
}

/// Whether two names of columns, indexes or constraints of one table are one to `engine`.
pub(crate) fn same_part(engine: EngineKind, a: &str, b: &str) -> bool {
    same(engine, a, b) || engine.is_mysql_family() && a.eq_ignore_ascii_case(b)
}

/// `name` in a spelling that is equal for all names that are the same.
pub(crate) fn folded(engine: EngineKind, name: &str) -> String {
    if engine == EngineKind::Sqlite {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

/// Both sides with every reference spelled as what it refers to was declared, and the columns of a
/// table that both have as `left` spells them. The names of objects stay: they are how the user
/// finds them.
pub(crate) fn aligned<'a>(
    left: Side<'a>,
    right: Side<'a>,
) -> (Cow<'a, DatabaseModel>, Cow<'a, DatabaseModel>) {
    let engine = left.engine;
    if engine != EngineKind::Sqlite && !engine.is_mysql_family() {
        return (Cow::Borrowed(left.model), Cow::Borrowed(right.model));
    }
    let left = as_declared(engine, Cow::Borrowed(left.model));
    let mut right = Cow::Borrowed(right.model);
    let mut renamed = Vec::new();
    let tables = tables(&left);
    for (s, schema) in right.schemas.iter().enumerate() {
        for (i, o) in schema.objects.iter().enumerate() {
            let old = tables.get(&(schema.name.as_str(), o.meta.name.as_str()));
            for (c, new) in columns(o).into_iter().flatten().enumerate() {
                let mut old = old.into_iter().copied().flatten().map(|c| &c.name);
                if let Some(name) = old.find(|n| same_part(engine, n, &new.name))
                    && *name != new.name
                {
                    renamed.push((s, i, c, name.clone()));
                }
            }
        }
    }
    drop(tables);
    for (s, i, c, name) in renamed {
        if let Body::Table(t) = &mut right.to_mut().schemas[s].objects[i].body {
            t.columns[c].name = name;
        }
    }
    let right = as_declared(engine, right);
    (left, right)
}

fn columns(o: &Object) -> Option<&Vec<Column>> {
    match &o.body {
        Body::Table(t) => Some(&t.columns),
        _ => None,
    }
}

/// The columns of every table. A server can hold many thousands.
fn tables(model: &DatabaseModel) -> Tables<'_> {
    let mut out = HashMap::new();
    for schema in &model.schemas {
        for o in &schema.objects {
            if let Some(columns) = columns(o) {
                out.insert((schema.name.as_str(), o.meta.name.as_str()), columns);
            }
        }
    }
    out
}

/// The name in `declared` that `written` is, when it is spelled otherwise.
fn other_spelling<'n>(
    declared: impl IntoIterator<Item = &'n String>,
    same: impl Fn(&str, &str) -> bool,
    written: &str,
) -> Option<String> {
    let mut found = None;
    for name in declared {
        if name == written {
            return None;
        }
        if same(name, written) {
            found = Some(name.clone());
        }
    }
    found
}

fn as_declared(engine: EngineKind, mut model: Cow<'_, DatabaseModel>) -> Cow<'_, DatabaseModel> {
    let places = |model: &DatabaseModel, fix: &dyn Fn(&SchemaModel, &Object) -> Option<Body>| {
        let mut out = Vec::new();
        for (s, schema) in model.schemas.iter().enumerate() {
            for (i, o) in schema.objects.iter().enumerate() {
                out.extend(fix(schema, o).map(|body| (s, i, body)));
            }
        }
        out
    };
    let set = |model: &mut Cow<'_, DatabaseModel>, fixed: Vec<(usize, usize, Body)>| {
        for (s, i, body) in fixed {
            model.to_mut().schemas[s].objects[i].body = body;
        }
    };
    // The tables first: the columns a foreign key points at are found by its table.
    if engine == EngineKind::Sqlite {
        let fixed = places(&model, &|schema, o| relations(engine, &model, schema, o));
        set(&mut model, fixed);
    }
    let fixed = {
        let tables = tables(&model);
        places(&model, &|_, o| column_names(engine, &tables, o))
    };
    set(&mut model, fixed);
    model
}

/// The relations a trigger is on and a foreign key points at.
fn relations(
    engine: EngineKind,
    model: &DatabaseModel,
    schema: &SchemaModel,
    o: &Object,
) -> Option<Body> {
    let spelled = |schema: &SchemaModel, written: &str| {
        let relations = schema.objects.iter().filter(|o| o.meta.kind.is_relation());
        let names = relations.map(|o| &o.meta.name);
        other_spelling(names, |a, b| same(engine, a, b), written)
    };
    match &o.body {
        Body::Trigger(t) => {
            let table = spelled(schema, &t.table.1)?;
            let mut t = t.clone();
            t.table.1 = table;
            Some(Body::Trigger(t))
        }
        Body::Table(t) => {
            let table = |c: &Constraint| {
                let f = c.foreign.as_ref()?;
                spelled(model.schema(&f.schema)?, &f.table)
            };
            t.constraints.iter().find_map(&table)?;
            let mut t = t.clone();
            for c in &mut t.constraints {
                if let (Some(table), Some(f)) = (table(c), &mut c.foreign) {
                    f.table = table;
                }
            }
            Some(Body::Table(t))
        }
        _ => None,
    }
}

/// `name` of `` `name` `` or `"name"`: an identifier written with its quotes, as the catalog
/// reports an index key.
pub(crate) fn unquoted(text: &str) -> Option<String> {
    for q in ['`', '"'] {
        if let Some(inner) = text.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            let doubled = format!("{q}{q}");
            // A quote inside that is not doubled means this is more than one identifier.
            if inner.replace(&doubled, "").contains(q) {
                return None;
            }
            return Some(inner.replace(&doubled, &q.to_string()));
        }
    }
    None
}

/// `` `note`(20) `` or `note(20)`: a column and the length of the key prefix.
pub(crate) fn prefixed(expr: &str) -> Option<(String, &str)> {
    let rest = expr.strip_suffix(')')?;
    let (head, length) = rest.rsplit_once('(')?;
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let name = unquoted(head).unwrap_or_else(|| head.to_owned());
    (!name.is_empty()).then_some((name, length))
}

/// The columns of which an index counts only the first characters, with how many, sorted. A unique
/// index on the start of a column keeps out more values than one on the whole column.
pub(crate) fn lengths(index: &Index) -> Vec<(String, &str)> {
    let mut out: Vec<_> = index
        .keys
        .iter()
        .filter_map(|k| prefixed(&k.expr))
        .collect();
    out.sort_unstable();
    out
}

/// The column that a key of an index is, also with quotes or only its first characters; `None` for
/// an expression.
pub(crate) fn key_column<'c>(columns: &'c [Column], expr: &str) -> Option<&'c str> {
    let named = |name: &str| columns.iter().find(|c| c.name == name);
    let bare = || unquoted(expr).or_else(|| prefixed(expr).map(|(name, _)| name));
    let column = named(expr).or_else(|| named(&bare()?));
    column.map(|c| c.name.as_str())
}

/// The key of an index with its column spelled as in `columns`, when it is spelled otherwise. The
/// quotes the server reports it in and the length of the prefix stay.
fn key_as_declared(engine: EngineKind, columns: &[Column], expr: &str) -> Option<String> {
    let spelled = |written: &str| {
        let names = columns.iter().map(|c| &c.name);
        other_spelling(names, |a, b| same_part(engine, a, b), written)
    };
    if !engine.is_mysql_family() || columns.iter().any(|c| c.name == expr) {
        return spelled(expr);
    }
    let (name, length) = match prefixed(expr) {
        Some((name, length)) => (name, format!("({length})")),
        None => (
            unquoted(expr).unwrap_or_else(|| expr.to_owned()),
            String::new(),
        ),
    };
    let declared = spelled(&name)?;
    let quote = expr.chars().next().filter(|q| matches!(q, '`' | '"'));
    Some(match quote.map(String::from) {
        Some(q) => format!("{q}{}{q}{length}", declared.replace(&q, &q.repeat(2))),
        None => declared + &length,
    })
}

/// The columns that a constraint or index of a table names, here and in the table a foreign key
/// points at.
fn column_names(engine: EngineKind, tables: &Tables<'_>, o: &Object) -> Option<Body> {
    let Body::Table(t) = &o.body else { return None };
    let spelled = |columns: &[Column], written: &String| {
        let names = columns.iter().map(|c| &c.name);
        other_spelling(names, |a, b| same_part(engine, a, b), written)
    };
    let mut new: Option<TableBody> = None;
    for (at, c) in t.constraints.iter().enumerate() {
        for (n, name) in c.columns.iter().enumerate() {
            if let Some(declared) = spelled(&t.columns, name) {
                new.get_or_insert_with(|| t.clone()).constraints[at].columns[n] = declared;
            }
        }
        let Some(f) = &c.foreign else { continue };
        let Some(target) = tables.get(&(f.schema.as_str(), f.table.as_str())) else {
            continue;
        };
        for (n, name) in f.columns.iter().enumerate() {
            if let Some(declared) = spelled(target, name)
                && let Some(f) = &mut new.get_or_insert_with(|| t.clone()).constraints[at].foreign
            {
                f.columns[n] = declared;
            }
        }
    }
    for (at, i) in t.indexes.iter().enumerate() {
        for (n, key) in i.keys.iter().enumerate() {
            if let Some(declared) = key_as_declared(engine, &t.columns, &key.expr) {
                new.get_or_insert_with(|| t.clone()).indexes[at].keys[n].expr = declared;
            }
        }
        for (n, name) in i.include.iter().enumerate() {
            if let Some(declared) = spelled(&t.columns, name) {
                new.get_or_insert_with(|| t.clone()).indexes[at].include[n] = declared;
            }
        }
    }
    new.map(Body::Table)
}

// ---- one spelling --------------------------------------------------------------------------------

/// A SQLite model in which every name that is the same is spelled the same.
pub(crate) fn fold_model(model: &DatabaseModel) -> DatabaseModel {
    let mut model = model.clone();
    for schema in &mut model.schemas {
        schema.name.make_ascii_lowercase();
        for o in &mut schema.objects {
            o.meta.name.make_ascii_lowercase();
            match &mut o.body {
                Body::Trigger(t) => {
                    t.table.0.make_ascii_lowercase();
                    t.table.1.make_ascii_lowercase();
                }
                Body::Table(t) => fold_table(t),
                _ => {}
            }
        }
    }
    model
}

fn fold_table(t: &mut TableBody) {
    for i in &mut t.indexes {
        i.name.make_ascii_lowercase();
        i.include.iter_mut().for_each(|n| n.make_ascii_lowercase());
        for key in &mut i.keys {
            // Not the text of an expression, which can hold strings.
            if t.columns.iter().any(|c| c.name == key.expr) {
                key.expr.make_ascii_lowercase();
            }
        }
    }
    for c in &mut t.constraints {
        c.name.make_ascii_lowercase();
        c.columns.iter_mut().for_each(|n| n.make_ascii_lowercase());
        if let Some(f) = &mut c.foreign {
            f.schema.make_ascii_lowercase();
            f.table.make_ascii_lowercase();
            f.columns.iter_mut().for_each(|n| n.make_ascii_lowercase());
        }
    }
    for c in &mut t.columns {
        c.name.make_ascii_lowercase();
    }
}

/// The change as [`fold_model`] spells what it is about.
pub(crate) fn fold_change(change: &Change) -> Change {
    let mut change = change.clone();
    match &mut change.object {
        Subject::Schema(name) => name.make_ascii_lowercase(),
        Subject::Object(key) => {
            key.schema.make_ascii_lowercase();
            key.name.make_ascii_lowercase();
            key.qualifier.make_ascii_lowercase();
        }
    }
    if let ChangeKind::Alter(ops) = &mut change.kind {
        for op in ops {
            match op {
                AlterOp::AddColumn(name)
                | AlterOp::DropColumn(name)
                | AlterOp::AlterColumn { name, .. }
                | AlterOp::AddConstraint(name)
                | AlterOp::DropConstraint(name)
                | AlterOp::AddIndex(name)
                | AlterOp::DropIndex(name) => name.make_ascii_lowercase(),
                _ => {}
            }
        }
    }
    change
}
