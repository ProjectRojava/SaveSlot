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

/// The default privileges of one schema as lines the user can edit:
/// `owner TABLES grantee SELECT, INSERT [WITH GRANT OPTION]` (the owner is the role whose future
/// objects the rule covers).
pub fn default_privileges_text(rows: &[DefaultPrivilege]) -> String {
    let mut groups: Vec<(&DefaultPrivilege, Vec<&str>)> = Vec::new();
    for r in rows {
        match groups.iter_mut().find(|(f, _)| {
            (&f.role, f.kind, &f.grantee, f.grantable) == (&r.role, r.kind, &r.grantee, r.grantable)
        }) {
            Some((_, p)) => p.push(&r.privilege),
            None => groups.push((r, vec![&r.privilege])),
        }
    }
    groups
        .into_iter()
        .map(|(f, p)| {
            format!(
                "{} {} {} {}{}",
                f.role,
                f.kind.keyword(),
                f.grantee,
                p.join(", "),
                if f.grantable {
                    " WITH GRANT OPTION"
                } else {
                    ""
                }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The inverse of [`default_privileges_text`], for `schema` (`None`: every schema).
pub fn parse_default_privileges(
    text: &str,
    schema: Option<&str>,
) -> Result<Vec<DefaultPrivilege>, DraftError> {
    use saveslot_model::DefaultKind::*;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (body, grantable) = match line.strip_suffix("WITH GRANT OPTION") {
            Some(b) => (b.trim_end(), true),
            None => (line, false),
        };
        let mut words = body.splitn(4, ' ');
        let (Some(role), Some(kind), Some(grantee), Some(privileges)) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(invalid(format!(
                "`{line}`: write owner KIND grantee PRIVILEGE, PRIVILEGE"
            )));
        };
        let kind = match kind.to_ascii_uppercase().as_str() {
            "TABLES" => Tables,
            "SEQUENCES" => Sequences,
            "FUNCTIONS" => Functions,
            "TYPES" => Types,
            "SCHEMAS" => Schemas,
            other => {
                return Err(invalid(format!(
                    "`{other}` is not TABLES, SEQUENCES, FUNCTIONS, TYPES or SCHEMAS."
                )));
            }
        };
        for p in privileges
            .split(',')
            .map(|p| p.trim().to_ascii_uppercase())
            .filter(|p| !p.is_empty())
        {
            out.push(DefaultPrivilege {
                role: role.to_owned(),
                schema: schema.map(str::to_owned),
                kind,
                grantee: grantee.to_owned(),
                privilege: p,
                grantable,
            });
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
    fn default_privileges_round_trip_through_their_text() {
        let rows = vec![dp("SELECT", false), dp("INSERT", false), {
            let mut g = dp("SELECT", true);
            g.grantee = "PUBLIC".into();
            g
        }];
        let text = default_privileges_text(&rows);
        assert_eq!(
            text,
            "owner TABLES reader SELECT, INSERT\nowner TABLES PUBLIC SELECT WITH GRANT OPTION"
        );
        let mut back = parse_default_privileges(&text, Some("app")).unwrap();
        let mut want = rows;
        back.sort();
        want.sort();
        assert_eq!(back, want);
        assert!(parse_default_privileges("owner TABLES", None).is_err());
        assert!(parse_default_privileges("owner TABLEZ x SELECT", None).is_err());
        assert!(parse_default_privileges("", None).unwrap().is_empty());
    }

    #[test]
    fn a_hostile_privilege_name_is_refused() {
        let mut bad = dp("SELECT; DROP TABLE x", false);
        bad.privilege = "SELECT; DROP TABLE x".into();
        assert!(default_privilege_statements(EngineKind::Postgres, &[], &[bad]).is_err());
    }
}
