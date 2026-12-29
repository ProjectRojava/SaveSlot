//! What a change to a PostgreSQL table does to the tables below it that the comparison may not hold:
//! a comparison is of one schema, and partitions and tables that inherit (`INHERITS`) can be in
//! another (ADR-098).

use std::collections::BTreeSet;

use saveslot_core::EngineKind;
use saveslot_model::{DatabaseModel, ObjectKey, ObjectKind, TableBody, TableLink};

use super::{Compare, table};

type Name = (String, String);

/// What is below the tables of `schema`; `None` when nobody looked.
fn links<'a>(model: &'a DatabaseModel, schema: &str) -> Option<&'a [TableLink]> {
    model.schema(schema)?.below.as_deref()
}

/// The tables right below `of`.
fn children<'a>(links: &'a [TableLink], of: &'a Name) -> impl Iterator<Item = &'a Name> {
    links
        .iter()
        .filter(move |l| l.parent == *of)
        .map(|l| &l.child)
}

fn is_partitioned(t: &TableBody) -> bool {
    t.partition.as_ref().is_some_and(|p| p.strategy.is_some())
}

/// Whether dropping a column of the PostgreSQL table `key` would take it from tables that inherit
/// from it too, as far as is known. `ONLY` leaves it to them; partitions cannot keep theirs.
pub(crate) fn may_have_heirs(model: &DatabaseModel, key: &ObjectKey) -> bool {
    let name = (key.schema.clone(), key.name.clone());
    key.kind == ObjectKind::Table
        && links(model, &key.schema).is_none_or(|links| children(links, &name).next().is_some())
}

/// The tables that inherit right from `of`, which is not partitioned.
pub(super) fn heirs<'a>(model: &'a DatabaseModel, of: &'a Name) -> Vec<&'a Name> {
    let plain = table(model, &of.0, &of.1).is_some_and(|t| !is_partitioned(t));
    let links = links(model, &of.0).filter(|_| plain).unwrap_or_default();
    children(links, of).collect()
}

/// `a`, `a and b`, `a, b and c`.
fn listed(names: &BTreeSet<&Name>) -> String {
    let names: Vec<String> = names.iter().map(|(s, t)| format!("{s}.{t}")).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, others)) => format!("{} and {last}", others.join(", ")),
        None => String::new(),
    }
}

/// Which of the tables below another one a warning is about.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// Those that go when it is dropped. One that is compared has a change of its own, which is
    /// about what is below it too.
    Dropped,
    /// Those that lose what it loses and are not compared: also below a compared one that stays.
    Column,
    /// Every one.
    All,
}

impl Compare<'_> {
    fn below<'n>(&'n self, of: &'n Name, reach: Reach) -> Option<BTreeSet<&'n Name>> {
        let (left, right) = (self.left.model, self.right.model);
        let links = links(left, &of.0)?;
        let parent = |model, (schema, name): &Name| {
            let partition = table(model, schema, name)?.partition.as_ref()?;
            partition.parent.clone()
        };
        let mut out = BTreeSet::new();
        let mut seen = BTreeSet::from([of]);
        let mut todo = vec![of];
        while let Some(of) = todo.pop() {
            for child in children(links, of) {
                let compared = table(left, &child.0, &child.1).is_some();
                // One that leaves its parent does so before that changes.
                let leaves = table(right, &child.0, &child.1).is_some()
                    && parent(left, child) != parent(right, child);
                let passed = match reach {
                    Reach::Dropped => !compared,
                    Reach::Column => !(compared && leaves),
                    Reach::All => true,
                };
                if !passed || !seen.insert(child) {
                    continue;
                }
                todo.push(child);
                if !compared || reach == Reach::All {
                    out.insert(child);
                }
            }
        }
        Some(out)
    }

    /// The warning of a table that is dropped, with every partition that goes along.
    pub(super) fn drop_table_risk(&self, key: &ObjectKey, t: &TableBody) -> String {
        let risk = "the table and all its rows are deleted";
        if self.left.engine != EngineKind::Postgres || !is_partitioned(t) {
            return risk.to_owned();
        }
        let name = (key.schema.clone(), key.name.clone());
        match self.below(&name, Reach::Dropped) {
            None => format!("{risk}; partitions in other schemas were not checked"),
            Some(names) => match names.len() {
                0 => risk.to_owned(),
                1 => format!("{risk}, with its partition {}", listed(&names)),
                _ => format!("{risk}, with its partitions {}", listed(&names)),
            },
        }
    }

    /// The warning of a column that is dropped. Partitions lose it too; tables that inherit it
    /// keep it, see [`may_have_heirs`].
    pub(super) fn drop_column_risk(&self, key: &ObjectKey, t: &TableBody, column: &str) -> String {
        let risk = format!("column {column} and its data are deleted");
        if self.left.engine != EngineKind::Postgres {
            return risk;
        }
        if is_partitioned(t) {
            return risk + &self.also_in(key, t);
        }
        let name = (key.schema.clone(), key.name.clone());
        let kept = self.below(&name, Reach::Column).unwrap_or_default();
        match kept.len() {
            0 => risk,
            1 => format!("{risk}; {} keeps its own", listed(&kept)),
            _ => format!("{risk}; {} keep their own", listed(&kept)),
        }
    }

    /// The end of a warning about values of `key` that its partitions, or the tables that inherit
    /// from it, lose as well.
    pub(super) fn also_in(&self, key: &ObjectKey, t: &TableBody) -> String {
        if self.left.engine != EngineKind::Postgres {
            return String::new();
        }
        let name = (key.schema.clone(), key.name.clone());
        let (reach, unknown) = if is_partitioned(t) {
            (Reach::Column, "partitions in other schemas")
        } else {
            (Reach::All, "tables that inherit from it")
        };
        match self.below(&name, reach) {
            None => format!("; {unknown} were not checked"),
            Some(names) if names.is_empty() => String::new(),
            Some(names) => format!(", also in {}", listed(&names)),
        }
    }
}

#[cfg(test)]
mod tests;
