//! `ALTER DEFAULT PRIVILEGES` from the difference between two sets of default privileges
//! (Phase 15p). Pure: the grants editor shows these statements before anything runs.

use std::collections::BTreeSet;

use saveslot_core::{EngineKind, SchemaStatement, dialect_for};
use saveslot_model::DefaultPrivilege;

use crate::DraftError;

fn invalid(m: impl Into<String>) -> DraftError {
    DraftError::Invalid(m.into())
}

/// The statements that turn `old` into `new`: revokes first (so a changed grant option is revoked
/// and granted again), then grants. One statement per role, schema, kind, grantee and grant
/// option, with the privileges together.
pub fn default_privilege_statements(
    engine: EngineKind,
    old: &[DefaultPrivilege],
    new: &[DefaultPrivilege],
) -> Result<Vec<SchemaStatement>, DraftError> {
    let before: BTreeSet<&DefaultPrivilege> = old.iter().collect();
    let after: BTreeSet<&DefaultPrivilege> = new.iter().collect();
    let mut out = Vec::new();
    for (grant, set) in [
        (false, before.difference(&after)),
        (true, after.difference(&before)),
    ] {
        let mut groups: Vec<(Vec<&DefaultPrivilege>, String)> = Vec::new();
        for p in set {
            let key = (&p.role, &p.schema, p.kind, &p.grantee, p.grantable);
            match groups.iter_mut().find(|(g, _)| {
                let f = g[0];
                (&f.role, &f.schema, f.kind, &f.grantee, f.grantable) == key
            }) {
                Some((g, _)) => g.push(p),
                None => groups.push((vec![p], String::new())),
            }
        }
        for (g, _) in groups {
            let f = g[0];
            let d = dialect_for(engine);
            let q = |n: &str| d.quote_ident(n).map_err(|e| invalid(e.to_string()));
            let privileges = g
                .iter()
                .map(|p| p.privilege.to_ascii_uppercase())
                .collect::<Vec<_>>()
                .join(", ");
            if g.iter().any(|p| {
                !p.privilege
                    .chars()
                    .all(|c| c.is_ascii_alphabetic() || c == ' ')
            }) {
                return Err(invalid("A privilege name has characters it cannot have."));
            }
            let grantee = if f.grantee.eq_ignore_ascii_case("PUBLIC") {
                "PUBLIC".to_owned()
            } else {
                q(&f.grantee)?
            };
            let scope = match &f.schema {
                Some(s) => format!(" IN SCHEMA {}", q(s)?),
                None => String::new(),
            };
            let head = format!("ALTER DEFAULT PRIVILEGES FOR ROLE {}{scope}", q(&f.role)?);
            let sql = if grant {
                let option = if f.grantable {
                    " WITH GRANT OPTION"
                } else {
                    ""
                };
                format!(
                    "{head} GRANT {privileges} ON {} TO {grantee}{option}",
                    f.kind.keyword()
                )
            } else {
                format!(
                    "{head} REVOKE {privileges} ON {} FROM {grantee}",
                    f.kind.keyword()
                )
            };
            out.push(SchemaStatement::new(sql, f.role.clone()));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use saveslot_model::DefaultKind;

    fn dp(priv_: &str, grantable: bool) -> DefaultPrivilege {
        DefaultPrivilege {
            role: "owner".into(),
            schema: Some("app".into()),
            kind: DefaultKind::Tables,
            grantee: "reader".into(),
            privilege: priv_.into(),
            grantable,
        }
    }

    fn sql(s: &[SchemaStatement]) -> Vec<String> {
        s.iter().map(|s| s.sql.clone()).collect()
    }

    #[test]
    fn grants_group_their_privileges_and_revokes_come_first() {
        let old = [dp("INSERT", false)];
        let new = [dp("SELECT", false), dp("UPDATE", false)];
        let got = default_privilege_statements(EngineKind::Postgres, &old, &new).unwrap();
        assert_eq!(
            sql(&got),
            [
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "owner" IN SCHEMA "app" REVOKE INSERT ON TABLES FROM "reader""#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "owner" IN SCHEMA "app" GRANT SELECT, UPDATE ON TABLES TO "reader""#,
            ]
        );
    }

    #[test]
    fn a_changed_grant_option_revokes_and_grants_again_and_public_is_not_quoted() {
        let mut a = dp("SELECT", false);
        a.grantee = "PUBLIC".into();
        a.schema = None;
        let mut b = a.clone();
        b.grantable = true;
        let got = default_privilege_statements(EngineKind::Cockroach, &[a.clone()], &[b]).unwrap();
        assert_eq!(
            sql(&got),
            [
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "owner" REVOKE SELECT ON TABLES FROM PUBLIC"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "owner" GRANT SELECT ON TABLES TO PUBLIC WITH GRANT OPTION"#,
            ]
        );
        assert!(
            default_privilege_statements(EngineKind::Postgres, &[a.clone()], &[a])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_hostile_privilege_name_is_refused() {
        let mut bad = dp("SELECT; DROP TABLE x", false);
        bad.privilege = "SELECT; DROP TABLE x".into();
        assert!(default_privilege_statements(EngineKind::Postgres, &[], &[bad]).is_err());
    }
}
