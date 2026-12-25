//! SQLite builds a table again to change it, which deletes its triggers and indexes, and so does
//! dropping a view. So the net also follows the statements themselves: what the changes leave
//! there has to be there after the last statement.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_core::sql::tokenize;
use saveslot_model::{Body, DatabaseModel, ObjectKey, TableBody, bare_word};

use super::{Held, Name, Part, World, parts_in, table_in};
use crate::ddl::Written;
use crate::diff::{Change, Subject, generated_name};

/// What goes with its table or view when that is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Hosted {
    Trigger,
    Index,
}

/// What a script leaves of the tables, views, triggers and indexes. All in ASCII lower case.
struct Database {
    relations: BTreeSet<Name>,
    /// The table or view a trigger or index is on.
    on: BTreeMap<(Hosted, Name), String>,
}

/// The word `at` of a statement, and whether it is that keyword and not a quoted name.
struct Words<'s> {
    list: Vec<&'s str>,
    at: usize,
}

impl<'s> Words<'s> {
    fn of(sql: &'s str) -> Self {
        let words = tokenize(sql).into_iter().map(|t| &sql[t.range]);
        let words =
            words.filter(|w| !(w.trim().is_empty() || w.starts_with("--") || w.starts_with("/*")));
        Self {
            list: words.collect(),
            at: 0,
        }
    }

    fn eat(&mut self, word: &str) -> bool {
        let is = self
            .list
            .get(self.at)
            .is_some_and(|w| w.eq_ignore_ascii_case(word));
        self.at += usize::from(is);
        is
    }

    fn word(&mut self) -> Option<String> {
        let word = bare_word(self.list.get(self.at)?)?.to_ascii_lowercase();
        self.at += 1;
        Some(word)
    }

    fn name(&mut self) -> Option<Name> {
        let first = self.word()?;
        if self.eat(".") {
            return Some((first, self.word()?));
        }
        Some(("main".to_owned(), first))
    }
}

impl Database {
    fn of(model: &DatabaseModel) -> Self {
        let mut out = Self {
            relations: BTreeSet::new(),
            on: BTreeMap::new(),
        };
        for schema in &model.schemas {
            for o in &schema.objects {
                let name = |n: &str| (schema.name.clone(), n.to_owned());
                if o.meta.kind.is_relation() {
                    out.relations.insert(name(&o.meta.name));
                }
                match &o.body {
                    Body::Trigger(t) => {
                        let key = (Hosted::Trigger, name(&o.meta.name));
                        out.on.insert(key, t.table.1.clone());
                    }
                    Body::Table(t) => {
                        for i in own_indexes(t) {
                            let key = (Hosted::Index, name(i));
                            out.on.insert(key, o.meta.name.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    fn run(&mut self, sql: &str) -> Option<()> {
        let mut words = Words::of(sql);
        if words.eat("alter") {
            words.eat("table");
            let old = words.name()?;
            if words.eat("rename") && words.eat("to") {
                let new = (old.0.clone(), words.word()?);
                for ((_, of), on) in &mut self.on {
                    if of.0 == old.0 && *on == old.1 {
                        on.clone_from(&new.1);
                    }
                }
                self.relations.remove(&old);
                self.relations.insert(new);
            }
            return Some(());
        }
        let create = words.eat("create");
        if !create && !words.eat("drop") {
            return Some(());
        }
        words.eat("unique");
        let kind = match words.word()?.as_str() {
            "table" | "view" => None,
            "trigger" => Some(Hosted::Trigger),
            "index" => Some(Hosted::Index),
            _ => return None,
        };
        let _ = words.eat("if") && (words.eat("not") || create) && words.eat("exists");
        words.eat("exists");
        let name = words.name()?;
        match (kind, create) {
            (None, true) => {
                self.relations.insert(name);
            }
            (None, false) => {
                self.on
                    .retain(|(_, of), on| of.0 != name.0 || *on != name.1);
                self.relations.remove(&name);
            }
            (Some(kind), true) => {
                while !words.eat("on") {
                    words.word();
                    words.list.get(words.at)?;
                }
                self.on.insert((kind, name), words.word()?);
            }
            (Some(kind), false) => {
                self.on.remove(&(kind, name));
            }
        }
        Some(())
    }
}

/// The indexes that are not there because of a constraint.
fn own_indexes(t: &TableBody) -> impl Iterator<Item = &String> {
    let names = Held::all(t).filter_map(|h| match h {
        Held::Index(_, i) => Some(&i.name),
        Held::Constraint(_) => None,
    });
    names.filter(|n| !generated_name(n))
}

impl World<'_> {
    /// What the ticked changes leave there and the script does not, with the change it is about.
    pub(super) fn left_out_by(
        &self,
        script: &Written,
        ticked: &[Change],
        left: &DatabaseModel,
    ) -> Vec<(ObjectKey, Option<Part>, usize)> {
        let mut there = Database::of(left);
        for s in &script.statements {
            // What it does not know deletes nothing.
            let _ = there.run(&s.sql);
        }
        let by = |schema: &str, relation: &str| {
            let at = ticked.iter().position(|c| {
                matches!(&c.object, Subject::Object(k)
                    if k.schema == schema && k.name == relation && k.kind.is_relation())
            });
            at.unwrap_or_default()
        };
        let mut out = Vec::new();
        for (key, o) in &self.objects {
            let name = |n: &str| (key.schema.clone(), n.to_owned());
            if key.kind.is_relation() && !there.relations.contains(&name(&key.name)) {
                out.push((key.clone(), None, by(&key.schema, &key.name)));
            }
            match &o.body {
                Body::Trigger(t) => {
                    let place = (Hosted::Trigger, name(&key.name));
                    if there.on.get(&place) != Some(&t.table.1) {
                        out.push((key.clone(), None, by(&key.schema, &t.table.1)));
                    }
                }
                Body::Table(t) => {
                    let at = by(&key.schema, &key.name);
                    for i in own_indexes(t) {
                        if !there.on.contains_key(&(Hosted::Index, name(i))) {
                            out.push((key.clone(), Some(Part::Index(i.clone())), at));
                        }
                    }
                }
                _ => {}
            }
        }
        out.extend(self.left_out_of_tables(script, ticked));
        out
    }

    /// The columns, constraints and indexes that a table built again does not get.
    fn left_out_of_tables(
        &self,
        script: &Written,
        ticked: &[Change],
    ) -> Vec<(ObjectKey, Option<Part>, usize)> {
        let target = super::all(&script.target);
        let mut out = Vec::new();
        for (by, change) in ticked.iter().enumerate() {
            let Subject::Object(key) = &change.object else {
                continue;
            };
            let (Some(t), Some(new)) = (
                table_in(&self.objects, &key.schema, &key.name),
                parts_in(&target, &key.schema, &key.name),
            ) else {
                continue;
            };
            for c in &t.columns {
                if !new.columns.iter().any(|d| d.name == c.name) {
                    out.push((key.clone(), Some(Part::Column(c.name.clone())), by));
                }
            }
            for h in Held::all(t) {
                let is = |n: Held<'_>| n.name() == h.name() || n.does_the_same(h);
                if !Held::all(new).any(is) {
                    out.push((key.clone(), Some(h.part()), by));
                }
            }
        }
        out
    }
}
