//! Types, domains and extensions (Phase 14h). What can be altered in place is; anything else
//! replaces the type: the old one is renamed out of the way, the new one created, the columns
//! converted, and the old one dropped once nothing uses it. Never `CASCADE`, which would drop
//! those columns.

use saveslot_core::EngineKind;
use saveslot_model::{Body, DatabaseModel, Object, ObjectKey, ObjectKind, TypeShape};

use super::{AlterOp, ChangeKind, Compare, Phase, Subject, grant_set};
use crate::normalize::normalize_expression as norm;

/// `text` without the qualifiers of `schema`: whether a server writes them depends on its search
/// path.
pub(crate) fn unqualified(text: &str, schema: &str) -> String {
    text.replace(&format!("\"{schema}\"."), "")
        // MySQL and MariaDB: the generator names a trigger's table and the object itself.
        .replace(&format!("`{schema}`."), "")
        .replace(&format!("{schema}."), "")
}

/// Whether a column of type `column` holds values of `schema.name` (or an array of them).
pub(crate) fn uses_type(column: &str, schema: &str, name: &str) -> bool {
    let bare = column.trim_end_matches("[]").replace('"', "");
    bare == name || bare.split_once('.') == Some((schema, name))
}

/// `schema.table.column` of every column of `model` holding the type.
pub(crate) fn columns_using(
    model: &DatabaseModel,
    schema: &str,
    name: &str,
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for s in &model.schemas {
        for o in &s.objects {
            let Body::Table(t) = &o.body else { continue };
            // A partition's columns are converted with its parent's.
            if t.partition.as_ref().is_some_and(|p| p.parent.is_some()) {
                continue;
            }
            for c in &t.columns {
                if uses_type(&c.type_name, schema, name) {
                    out.push((s.name.clone(), o.meta.name.clone(), c.name.clone()));
                }
            }
        }
    }
    out
}

/// The type names another type or domain is made of.
pub(crate) fn made_of(o: &Object) -> Vec<&str> {
    match &o.body {
        Body::Domain(d) => vec![&d.base_type],
        Body::Type(t) => match &t.shape {
            TypeShape::Composite(attributes) => {
                attributes.iter().map(|a| a.type_name.as_str()).collect()
            }
            TypeShape::Range { subtype } => vec![subtype],
            TypeShape::Enum(_) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn extension_version(o: &Object) -> Option<&str> {
    match &o.body {
        Body::Generic(g) => g
            .attrs
            .iter()
            .find(|(k, _)| k == "version")
            .map(|(_, v)| v.as_str()),
        _ => None,
    }
}

/// `old` with labels added: the additions, each with the label it goes before.
pub(crate) fn added_labels(
    old: &[String],
    new: &[String],
) -> Option<Vec<(String, Option<String>)>> {
    let kept: Vec<&String> = new.iter().filter(|l| old.contains(l)).collect();
    if kept.len() != old.len() || !kept.into_iter().eq(old) {
        return None;
    }
    Some(
        new.iter()
            .enumerate()
            .filter(|(_, l)| !old.contains(l))
            .map(|(i, label)| {
                let before = new[i + 1..].iter().find(|l| old.contains(l));
                (label.clone(), before.cloned())
            })
            .collect(),
    )
}

/// Whether `ALTER TYPE` can turn one composite into the other: what stays keeps its order, and
/// what is new goes at the end.
fn alterable(old: &[saveslot_model::Attribute], new: &[saveslot_model::Attribute]) -> bool {
    let has = |list: &[saveslot_model::Attribute], name: &str| list.iter().any(|a| a.name == name);
    let kept = old.iter().filter(|a| has(new, &a.name)).map(|a| &a.name);
    let first = new
        .iter()
        .take_while(|a| has(old, &a.name))
        .map(|a| &a.name);
    kept.eq(first)
}

impl Compare<'_> {
    /// Who owns a schema and who may use it.
    pub(super) fn schema_metadata(
        &mut self,
        a: &saveslot_model::SchemaModel,
        b: &saveslot_model::SchemaModel,
    ) {
        let mut ops = Vec::new();
        if !self.options.ignore_owners && a.owner != b.owner && b.owner.is_some() {
            ops.push(AlterOp::Owner);
        }
        if !self.options.ignore_grants && grant_set(&a.grants) != grant_set(&b.grants) {
            ops.push(AlterOp::Grants);
        }
        if !ops.is_empty() {
            self.plan.push(
                Phase::AlterOther,
                Subject::Schema(b.name.clone()),
                ChangeKind::Alter(ops),
                None,
            );
        }
    }

    pub(super) fn create_other(&mut self, key: &ObjectKey) -> bool {
        let phase = match key.kind {
            ObjectKind::Extension => Phase::CreateExtension,
            ObjectKind::Type | ObjectKind::Domain => Phase::CreateType,
            _ => return false,
        };
        self.plan.push(
            phase,
            Subject::Object(key.clone()),
            ChangeKind::Create,
            None,
        );
        true
    }

    pub(super) fn drop_other(&mut self, key: &ObjectKey) -> bool {
        let (phase, why) = match key.kind {
            ObjectKind::Extension => (
                Phase::DropExtension,
                "the extension's functions and types are removed",
            ),
            ObjectKind::Type | ObjectKind::Domain => (Phase::DropType, "the type is deleted"),
            _ => return false,
        };
        self.plan.push(
            phase,
            Subject::Object(key.clone()),
            ChangeKind::Drop,
            Some(why.into()),
        );
        true
    }

    pub(super) fn types(&mut self, key: &ObjectKey, a: &Object, b: &Object) {
        match (&a.body, &b.body) {
            (Body::Type(x), Body::Type(y)) => match (&x.shape, &y.shape) {
                (TypeShape::Enum(old), TypeShape::Enum(new)) => match added_labels(old, new) {
                    Some(added) => {
                        for (label, before) in added {
                            let op = AlterOp::AddValue { label, before };
                            self.alter(Phase::CreateType, key, op, None);
                        }
                    }
                    None => self.replace_type(key),
                },
                (TypeShape::Composite(old), TypeShape::Composite(new)) => {
                    let same = old.len() == new.len()
                        && old.iter().zip(new).all(|(a, b)| {
                            let local = |t: &str| unqualified(t, &key.schema);
                            a.name == b.name
                                && self.same_type(&local(&a.type_name), &local(&b.type_name))
                        });
                    if same {
                        return;
                    }
                    if self.right.engine == EngineKind::Postgres && alterable(old, new) {
                        let lost = old.iter().any(|o| new.iter().all(|n| n.name != o.name));
                        let risk = lost.then(|| "attributes and their values are deleted".into());
                        self.alter(Phase::CreateType, key, AlterOp::Attributes, risk);
                    } else {
                        self.replace_type(key);
                    }
                }
                (TypeShape::Range { subtype: old }, TypeShape::Range { subtype: new })
                    if self.same_type(old, new) => {}
                (old, new) => {
                    if old != new {
                        self.replace_type(key);
                    }
                }
            },
            (Body::Domain(x), Body::Domain(y)) => {
                let local = |text: &str| unqualified(text, &key.schema);
                if !self.same_type(&local(&x.base_type), &local(&y.base_type)) {
                    return self.replace_type(key);
                }
                let checks = |d: &saveslot_model::DomainBody| {
                    d.checks
                        .iter()
                        .map(|(n, e)| (n.clone(), norm(&local(e))))
                        .collect::<Vec<_>>()
                };
                let (old, new) = (checks(x), checks(y));
                let default =
                    |d: &saveslot_model::DomainBody| d.default.as_deref().map(|v| norm(&local(v)));
                if default(x) == default(y) && x.not_null == y.not_null && old == new {
                    return;
                }
                let tighter = (y.not_null && !x.not_null) || new.iter().any(|c| !old.contains(c));
                let risk = tighter.then(|| "fails if existing values break the new rules".into());
                self.alter(Phase::CreateType, key, AlterOp::Domain, risk);
            }
            _ => {
                if extension_version(a) != extension_version(b) {
                    self.alter(Phase::CreateExtension, key, AlterOp::ExtensionVersion, None);
                }
            }
        }
    }

    fn replace_type(&mut self, key: &ObjectKey) {
        let columns = columns_using(self.left.model, &key.schema, &key.name);
        for (schema, table, _) in &columns {
            self.reshaped.insert((schema.clone(), table.clone()));
        }
        let risk = "the type is replaced; converting a column fails if it holds a value the new \
                    type does not accept";
        self.alter(
            Phase::CreateType,
            key,
            AlterOp::ReplaceType,
            Some(risk.into()),
        );
        self.alter(Phase::DropType, key, AlterOp::DropReplaced, None);
    }
}

#[cfg(test)]
mod tests {
    use super::unqualified;

    #[test]
    fn a_backticked_schema_is_unqualified_like_a_double_quoted_one() {
        assert_eq!(
            unqualified("CREATE TRIGGER `s`.d_bi BEFORE INSERT ON `s`.d", "s"),
            "CREATE TRIGGER d_bi BEFORE INSERT ON d"
        );
        assert_eq!(
            unqualified("SELECT \"s\".t.id FROM \"s\".t", "s"),
            "SELECT t.id FROM t"
        );
    }
}
