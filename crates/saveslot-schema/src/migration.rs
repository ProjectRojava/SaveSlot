//! A migration under review (Phase 14o, ADR-068): which of a comparison's changes are ticked,
//! what ticking one pulls in, and the script of what is ticked. Pure: no I/O.

use saveslot_core::{EngineKind, SchemaStatement};
use saveslot_model::{ObjectKey, ObjectKind};

use crate::ddl::written;
use crate::diff::{AlterOp, Change, ChangeKind, ColumnChange, Side, Subject};
use crate::names::aligned;
use crate::{DdlError, DdlOptions, losses};

#[derive(Debug, Clone, Default)]
pub struct Migration {
    changes: Vec<Change>,
    ticked: Vec<bool>,
}

/// Where the object of an [`Entry`] is before the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Only on the side that is changed.
    Dropped,
    /// Only on the side that is matched.
    Created,
    Different,
}

/// What a list of the changes shows as one: a single change, or the two halves of something that
/// is dropped and created again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The indexes of its changes. They are only ticked together.
    pub changes: Vec<usize>,
    pub presence: Presence,
    /// What differs, in words; nothing where only one side has the object.
    pub what: String,
}

impl Migration {
    /// Destructive changes start unticked, and so does what needs one of them.
    pub fn new(changes: Vec<Change>) -> Self {
        let mut migration = Self {
            ticked: vec![true; changes.len()],
            changes,
        };
        for i in 0..migration.changes.len() {
            if migration.changes[i].destructive.is_some() {
                migration.set(i, false);
            }
        }
        migration
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// The changes as a list for people, in order.
    pub fn entries(&self) -> Vec<Entry> {
        let has = |object: &Subject, kind: &ChangeKind| {
            self.changes
                .iter()
                .any(|c| c.object == *object && c.kind == *kind)
        };
        let mut entries: Vec<Entry> = Vec::new();
        for (i, change) in self.changes.iter().enumerate() {
            let half = entries.iter_mut().find(|e| {
                e.changes.iter().any(|&k| {
                    change.together.contains(&k) && self.changes[k].object == change.object
                })
            });
            if let Some(entry) = half {
                entry.changes.push(i);
                entry.presence = Presence::Different;
                entry.what = "dropped and created again".to_owned();
                continue;
            }
            let (presence, what) = match &change.kind {
                ChangeKind::Drop => (Presence::Dropped, String::new()),
                ChangeKind::Create => (Presence::Created, String::new()),
                ChangeKind::Alter(ops) => {
                    let is_new = has(&change.object, &ChangeKind::Create)
                        && !has(&change.object, &ChangeKind::Drop);
                    let presence = match is_new {
                        true => Presence::Created,
                        false => Presence::Different,
                    };
                    (presence, describe_ops(ops))
                }
            };
            entries.push(Entry {
                changes: vec![i],
                presence,
                what,
            });
        }
        entries
    }

    pub fn is_ticked(&self, i: usize) -> bool {
        self.ticked.get(i) == Some(&true)
    }

    pub fn count(&self) -> usize {
        self.ticked.iter().filter(|t| **t).count()
    }

    /// Ticking also ticks what the change depends on, destructive or not; unticking also
    /// unticks what depends on it. The script never runs a change without what it needs. Both take
    /// along the other half of something that is replaced: what exists on both sides is never
    /// dropped without being made again.
    pub fn set(&mut self, i: usize, on: bool) {
        let mut todo = vec![i];
        while let Some(i) = todo.pop() {
            if self.ticked.get(i).is_none_or(|t| *t == on) {
                continue;
            }
            self.ticked[i] = on;
            todo.extend(&self.changes[i].together);
            if on {
                todo.extend(&self.changes[i].depends_on);
            } else {
                todo.extend(
                    (0..self.changes.len()).filter(|&k| self.changes[k].depends_on.contains(&i)),
                );
            }
        }
    }

    /// The ticked changes, in order, with their dependencies renumbered.
    pub fn ticked_changes(&self) -> Vec<Change> {
        let kept: Vec<usize> = (0..self.changes.len())
            .filter(|&i| self.is_ticked(i))
            .collect();
        kept.iter()
            .filter_map(|&i| self.changes.get(i).cloned())
            .map(|mut change| {
                for list in [&mut change.depends_on, &mut change.together] {
                    *list = list
                        .iter()
                        .filter_map(|d| kept.iter().position(|k| k == d))
                        .collect();
                }
                change
            })
            .collect()
    }

    /// The statements that make the ticked changes to `from`, reading what is new from `to`.
    /// Refused when they would delete something that is not ticked, whatever the dependencies say.
    pub fn script(
        &self,
        from: Side<'_>,
        to: Side<'_>,
        options: &DdlOptions,
    ) -> Result<Vec<SchemaStatement>, DdlError> {
        let ticked = self.ticked_changes();
        let (left, right) = aligned(from, to);
        let (from, to) = (
            Side {
                model: &left,
                ..from
            },
            Side {
                model: &right,
                ..to
            },
        );
        let script = written(&ticked, from, to, options)?;
        losses::check(&self.changes, &ticked, from, to, options, Some(&script))?;
        Ok(script.statements)
    }
}

/// A file or console script of `statements`. `changed` and `wanted` name the two sides in words
/// (profile and schema names, or a file folder): never a connection string.
pub fn migration_text(
    engine: EngineKind,
    changed: &str,
    wanted: &str,
    time: &str,
    statements: &[SchemaStatement],
) -> String {
    // A name with a newline in it must not leave the comment.
    let line = |s: &str| s.replace(['\n', '\r'], " ");
    let mut out = format!(
        "-- Migration written by SaveSlot, {}. Review it before running it.\n\
         -- Changes: {}\n-- To match: {}\n-- Engine: {}\n\n",
        line(time),
        line(changed),
        line(wanted),
        engine.display_name()
    );
    if statements.is_empty() {
        out.push_str("-- Nothing to change.\n");
    }
    for s in statements {
        out.push_str(&s.script());
        out.push_str("\n\n");
    }
    out
}

/// An object in words. Triggers, rules and policies have a name only together with their table.
pub(crate) fn object_words(key: &ObjectKey) -> String {
    let on = match key.kind {
        ObjectKind::Trigger | ObjectKind::Rule | ObjectKind::Policy => {
            format!(" on {}", key.qualifier)
        }
        _ => String::new(),
    };
    format!("{} {}{on}", key.kind.label(), key.name)
}

/// What one change does, in words.
pub fn describe(change: &Change) -> String {
    let what = match &change.object {
        Subject::Schema(name) => format!("schema {name}"),
        Subject::Object(k) => object_words(k),
    };
    match &change.kind {
        ChangeKind::Create => format!("Create {what}"),
        ChangeKind::Drop => format!("Drop {what}"),
        ChangeKind::Alter(ops) => format!("Change {what}: {}", describe_ops(ops)),
    }
}

fn describe_ops(ops: &[AlterOp]) -> String {
    let ops: Vec<String> = ops.iter().map(describe_op).collect();
    ops.join(", ")
}

fn describe_op(op: &AlterOp) -> String {
    match op {
        AlterOp::AddColumn(n) => format!("add column {n}"),
        AlterOp::DropColumn(n) => format!("drop column {n}"),
        AlterOp::AlterColumn { name, changes } => {
            let changes: Vec<&str> = changes
                .iter()
                .map(|c| match c {
                    ColumnChange::Type => "type",
                    ColumnChange::Nullability => "nullability",
                    ColumnChange::Default => "default",
                    ColumnChange::Identity => "identity",
                    ColumnChange::Generated => "generation",
                    ColumnChange::Collation => "collation",
                    ColumnChange::Comment => "comment",
                    ColumnChange::Attributes => "attributes",
                })
                .collect();
            format!("column {name} ({})", changes.join(", "))
        }
        AlterOp::ReorderColumns => "column order".into(),
        AlterOp::AddConstraint(n) => format!("add constraint {n}"),
        AlterOp::DropConstraint(n) => format!("drop constraint {n}"),
        AlterOp::AddIndex(n) => format!("add index {n}"),
        AlterOp::DropIndex(n) => format!("drop index {n}"),
        AlterOp::TableOptions => "table options".into(),
        AlterOp::SequenceOptions => "sequence options".into(),
        AlterOp::ReleaseSequence => "release from its column".into(),
        AlterOp::AddValue { label, .. } => format!("add value {label}"),
        AlterOp::Attributes => "attributes".into(),
        AlterOp::Domain => "default and checks".into(),
        AlterOp::ReplaceType => "replace the type".into(),
        AlterOp::DropReplaced => "drop the replaced type".into(),
        AlterOp::ExtensionVersion => "version".into(),
        AlterOp::AttachPartition => "attach as a partition".into(),
        AlterOp::DetachPartition => "detach from its parent".into(),
        AlterOp::Replace => "new definition".into(),
        AlterOp::Comment => "comment".into(),
        AlterOp::Owner => "owner".into(),
        AlterOp::Grants => "privileges".into(),
    }
}

#[cfg(test)]
mod property;

#[cfg(test)]
mod tests {
    use super::*;

    fn change(destructive: bool, depends_on: &[usize]) -> Change {
        Change {
            kind: ChangeKind::Create,
            object: Subject::Schema("s".into()),
            destructive: destructive.then(|| "data is lost".into()),
            depends_on: depends_on.to_vec(),
            together: Vec::new(),
        }
    }

    fn ticks(m: &Migration) -> Vec<bool> {
        (0..m.changes().len()).map(|i| m.is_ticked(i)).collect()
    }

    #[test]
    fn destructive_changes_and_what_needs_them_start_unticked() {
        let m = Migration::new(vec![
            change(false, &[]),
            change(true, &[0]),
            change(false, &[1]),
            change(false, &[0]),
        ]);
        assert_eq!(ticks(&m), [true, false, false, true]);
    }

    #[test]
    fn ticking_pulls_in_dependencies_and_unticking_drops_dependents() {
        let mut m = Migration::new(vec![
            change(true, &[]),
            change(true, &[0]),
            change(false, &[1]),
            change(false, &[]),
        ]);
        m.set(2, true);
        assert_eq!(ticks(&m), [true, true, true, true]);
        m.set(0, false);
        assert_eq!(ticks(&m), [false, false, false, true]);
    }

    #[test]
    fn the_two_halves_of_a_replacement_are_ticked_together() {
        // 0 and 3 replace something: 1 needs the drop, and the create needs 2, which is risky.
        let changes = || {
            let mut changes = vec![
                change(false, &[]),
                change(false, &[0]),
                change(true, &[]),
                change(false, &[0, 2]),
                change(false, &[]),
            ];
            changes[0].together = vec![3];
            changes[3].together = vec![0];
            changes
        };
        let mut m = Migration::new(changes());
        assert_eq!(ticks(&m), [false, false, false, false, true]);
        m.set(1, true);
        assert_eq!(ticks(&m), [true; 5]);
        m.set(3, false);
        assert_eq!(ticks(&m), [false, false, true, false, true]);
        m.set(0, true);
        assert_eq!(ticks(&m), [true, false, true, true, true]);
        m.set(2, false);
        assert_eq!(ticks(&m), [false, false, false, false, true]);
    }

    #[test]
    fn ticking_follows_dependencies_in_either_order() {
        let mut m = Migration::new(vec![change(false, &[1]), change(true, &[])]);
        assert_eq!(ticks(&m), [false, false]);
        m.set(0, true);
        assert_eq!(ticks(&m), [true, true]);
        m.set(1, false);
        assert_eq!(ticks(&m), [false, false]);
    }

    #[test]
    fn the_ticked_changes_are_renumbered() {
        let mut m = Migration::new(vec![
            change(true, &[]),
            change(false, &[]),
            change(false, &[1]),
        ]);
        m.set(2, true);
        let ticked = m.ticked_changes();
        assert_eq!(ticked.len(), 2);
        assert_eq!(ticked[1].depends_on, [0]);
    }

    #[test]
    fn what_is_dropped_and_made_again_is_one_entry() {
        let named = |name: &str, kind: ChangeKind| Change {
            kind,
            object: Subject::Schema(name.into()),
            ..change(false, &[])
        };
        let mut changes = vec![
            named("seen", ChangeKind::Drop),
            named("gone", ChangeKind::Drop),
            named("new", ChangeKind::Create),
            named("seen", ChangeKind::Create),
            named("orders", ChangeKind::Alter(vec![AlterOp::Comment])),
            named("new", ChangeKind::Alter(vec![AlterOp::Comment])),
        ];
        changes[0].together = vec![3];
        changes[3].together = vec![0];
        let m = Migration::new(changes);
        let entries = m.entries();
        let of = |group: Presence| -> Vec<&[usize]> {
            let all = entries.iter().filter(|e| e.presence == group);
            all.map(|e| e.changes.as_slice()).collect()
        };
        assert_eq!(of(Presence::Dropped), [[1]]);
        // What is added to something new is on the same side as it.
        assert_eq!(of(Presence::Created), [[2], [5]]);
        assert_eq!(of(Presence::Different), [&[0, 3][..], &[4]]);
        let what: Vec<&str> = entries.iter().map(|e| e.what.as_str()).collect();
        assert_eq!(
            what,
            ["dropped and created again", "", "", "comment", "comment"]
        );
    }

    #[test]
    fn the_header_cannot_be_broken_out_of_by_a_name() {
        let text = migration_text(EngineKind::Postgres, "a\nDROP TABLE t; --", "b", "now", &[]);
        assert!(
            text.lines().all(|l| l.is_empty() || l.starts_with("--")),
            "{text}"
        );
    }
}
