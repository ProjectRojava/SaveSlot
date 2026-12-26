//! Routines, triggers, rules and policies (Phase 14i): kinds defined by the server's own
//! `CREATE` text, which is what is compared and written. Plus who may do what with any object.
//!
//! What depends on a routine is found by name in the text of triggers, policies and views:
//! CockroachDB records no dependencies on functions.

use std::collections::{BTreeSet, HashSet};

use saveslot_core::EngineKind;
use saveslot_model::{Body, Grant, Object, ObjectKey, ObjectKind, mentions};

use super::{AlterOp, ChangeKind, Compare, Phase, Subject, types::unqualified};
use crate::normalize::normalize_expression as norm;

/// Kinds that hang on a relation and go with it.
pub(crate) fn is_attached(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Trigger | ObjectKind::Rule | ObjectKind::Policy
    )
}

pub(crate) fn is_routine(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Function | ObjectKind::Procedure)
}

/// A MySQL or MariaDB event: a scheduled statement, recreated when it changes.
pub(crate) fn is_event(kind: ObjectKind) -> bool {
    kind == ObjectKind::Event
}

/// Routines, triggers, rules, policies and events: they share names with other objects and each
/// other.
pub(crate) fn is_code(kind: ObjectKind) -> bool {
    is_attached(kind) || is_routine(kind) || is_event(kind)
}

/// The relation a trigger, rule or policy is on.
pub(crate) fn attached_to(o: &Object) -> Option<&str> {
    match &o.body {
        Body::Trigger(t) => Some(&t.table.1),
        Body::Generic(g) => g
            .attrs
            .iter()
            .find(|(k, _)| k == "table")
            .map(|(_, v)| v.as_str()),
        _ => None,
    }
}

/// The body of a routine: what stands between its dollar quotes.
fn routine_body(definition: &str) -> Option<&str> {
    let open = definition.find('$')?;
    let tag_end = open + 1 + definition[open + 1..].find('$')? + 1;
    let tag = &definition[open..tag_end];
    let rest = &definition[tag_end..];
    Some(&rest[..rest.rfind(tag)?])
}

/// What a `Grant` gives, without the order the server lists it in.
pub(crate) fn grant_set(grants: &[Grant]) -> BTreeSet<(Option<&str>, &str, &str, bool)> {
    grants
        .iter()
        .map(|g| {
            (
                g.column.as_deref(),
                g.grantee.as_str(),
                g.privilege.as_str(),
                g.grantable,
            )
        })
        .collect()
}

impl Compare<'_> {
    pub(super) fn create_code(&mut self, key: &ObjectKey) -> bool {
        let phase = if is_routine(key.kind) {
            Phase::CreateRoutine
        } else if is_attached(key.kind) || is_event(key.kind) {
            Phase::CreateTrigger
        } else {
            return false;
        };
        self.plan.push(
            phase,
            Subject::Object(key.clone()),
            ChangeKind::Create,
            None,
        );
        true
    }

    /// `relation_stays`: whether the relation of a trigger, rule or policy is still there.
    pub(super) fn drop_code(&mut self, key: &ObjectKey, relation_stays: bool) -> bool {
        let (phase, why) = if is_routine(key.kind) {
            (Phase::DropRoutine, "the routine is deleted")
        } else if is_event(key.kind) {
            (Phase::DropTrigger, "the event is deleted")
        } else if is_attached(key.kind) {
            if !relation_stays {
                return true;
            }
            (Phase::DropTrigger, "it stops applying to the table")
        } else {
            return false;
        };
        self.plan.push(
            phase,
            Subject::Object(key.clone()),
            ChangeKind::Drop,
            Some(why.into()),
        );
        true
    }

    /// Drops and creates again, for what cannot be changed in place.
    pub(super) fn recreate_code(&mut self, key: &ObjectKey) {
        let drop = if is_routine(key.kind) {
            Phase::DropRoutine
        } else {
            Phase::DropTrigger
        };
        let create = if is_routine(key.kind) {
            Phase::CreateRoutine
        } else {
            Phase::CreateTrigger
        };
        for (phase, kind) in [(drop, ChangeKind::Drop), (create, ChangeKind::Create)] {
            self.plan
                .push(phase, Subject::Object(key.clone()), kind, None);
        }
    }

    fn same_text(&self, schema: &str, a: Option<&str>, b: Option<&str>) -> bool {
        let text = |t: Option<&str>| t.map(|t| norm(&unqualified(t, schema)));
        text(a) == text(b)
    }

    /// Compares two objects of one of these kinds. Returns whether it was recreated.
    pub(super) fn code(&mut self, key: &ObjectKey, a: &Object, b: &Object) -> bool {
        match (&a.body, &b.body) {
            (Body::Routine(x), Body::Routine(y)) => {
                // Two engines never write a definition the same way: their bodies are compared.
                let same = if self.left.engine == self.right.engine {
                    self.same_text(&key.schema, x.source.as_deref(), y.source.as_deref())
                } else {
                    fn body(s: &Option<String>) -> Option<&str> {
                        s.as_deref().and_then(routine_body)
                    }
                    self.same_text(&key.schema, body(&x.source), body(&y.source))
                        && x.language == y.language
                };
                // `CREATE OR REPLACE` keeps the argument names and the result.
                let signature = |args: &str, returns: &Option<String>| {
                    (
                        norm(&unqualified(args, &key.schema)),
                        returns.as_deref().map(|r| unqualified(r, &key.schema)),
                    )
                };
                if self.left.engine == self.right.engine
                    && signature(&x.arguments, &x.returns) != signature(&y.arguments, &y.returns)
                {
                    self.recreate_code(key);
                    return true;
                }
                if !same {
                    self.alter(Phase::AlterRoutine, key, AlterOp::Replace, None);
                }
                false
            }
            (Body::Trigger(x), Body::Trigger(y)) => {
                let same = self.same_text(
                    &key.schema,
                    x.definition.as_deref(),
                    y.definition.as_deref(),
                ) && (x.enabled == y.enabled || self.right.engine == EngineKind::Sqlite);
                if !same {
                    self.recreate_code(key);
                }
                !same
            }
            _ => {
                let same = self.same_text(&key.schema, a.source(), b.source());
                if !same {
                    self.recreate_code(key);
                }
                !same
            }
        }
    }

    /// Triggers, rules and policies that did not change but cannot stay where they are: their
    /// relation is made again, it changes a column's type, or what they call is recreated.
    pub(super) fn carry_along(
        &mut self,
        shaky: &HashSet<(String, String)>,
        routines: &HashSet<(String, String)>,
    ) {
        let done: HashSet<ObjectKey> = self
            .plan
            .changes
            .iter()
            .filter(|p| !matches!(p.change.kind, ChangeKind::Alter(_)))
            .filter_map(|p| match &p.change.object {
                Subject::Object(k) if is_attached(k.kind) => Some(k.clone()),
                _ => None,
            })
            .collect();
        let mut again = Vec::new();
        for schema in &self.right.model.schemas {
            let Some(old) = self.left.model.schema(&schema.name) else {
                continue;
            };
            for o in &schema.objects {
                if !is_attached(o.meta.kind) {
                    continue;
                }
                let key = ObjectKey::of(&schema.name, o);
                let kept = old
                    .objects
                    .iter()
                    .any(|p| ObjectKey::of(&old.name, p) == key);
                if done.contains(&key) || !kept {
                    continue;
                }
                let relation = attached_to(o).map(|t| (schema.name.clone(), t.to_owned()));
                let is_in = |set: &HashSet<_>| relation.as_ref().is_some_and(|r| set.contains(r));
                let calls = o
                    .source()
                    .is_some_and(|text| routines.iter().any(|(_, name)| mentions(text, name)));
                if is_in(shaky) || calls {
                    again.push((key, is_in(&self.replaced)));
                }
            }
        }
        for (key, waits) in again {
            self.recreate_code(&key);
            if !waits {
                self.unchanged.insert(key);
            }
        }
    }
}
