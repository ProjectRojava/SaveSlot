//! MySQL and MariaDB accounts and roles in the role dialog: `user@host`, a password, a lock and
//! role memberships. The password is never part of a statement here: they carry
//! [`MYSQL_PASSWORD_MASK`] and the dialog swaps the value in as it runs them.

use std::collections::BTreeSet;

use saveslot_core::{EngineKind, SchemaStatement, dialect_for};

use super::{FieldValue, FormField, NAME, Role, flag, invalid, line};
use crate::{DraftError, account_sql};

/// The text a password has in every statement that leaves the draft.
pub const MYSQL_PASSWORD_MASK: &str = "IDENTIFIED BY '***'";

pub(super) fn attribute_fields(role: Option<&Role>) -> Vec<FormField> {
    let mut name = line(
        NAME,
        role.map(|r| r.name.clone()).unwrap_or_default(),
        "user@host; the host is % when left out",
    );
    name.locked = role.is_some();
    vec![
        name,
        flag("Can log in", role.is_none_or(|r| r.login)),
        line(
            "Member of",
            role.map(|r| r.member_of.join(", ")).unwrap_or_default(),
            "Roles, comma-separated",
        ),
        FormField {
            value: FieldValue::Secret(String::new()),
            ..line("Password", "", "Blank keeps it; never shown or saved")
        },
    ]
}

/// `CREATE USER` / `CREATE ROLE` / `ALTER USER`, then `GRANT`/`REVOKE` for the roles.
pub(super) fn statements(
    engine: EngineKind,
    old: Option<&Role>,
    new: &Role,
) -> Result<Vec<SchemaStatement>, DraftError> {
    let d = dialect_for(engine);
    let name = new.name.trim();
    // A MariaDB role has no host.
    let role_only = engine == EngineKind::MariaDb
        && match old {
            Some(o) => o.name.ends_with('@'),
            None => !new.login,
        };
    let account = if role_only {
        let user = name.rsplit_once('@').map_or(name, |(user, _)| user);
        account_sql(d, &format!("{user}@"))?
    } else {
        account_sql(d, name)?
    };
    let mut out = Vec::new();
    let mut push = |sql: String| out.push(SchemaStatement::new(sql, name));
    match old {
        None if new.login => {
            if !new.set_password {
                return Err(invalid(
                    "A new account needs a password: without one, anyone could log in as it.",
                ));
            }
            push(format!("CREATE USER {account} {MYSQL_PASSWORD_MASK}"));
        }
        None => {
            if new.set_password {
                return Err(invalid("A role has no password."));
            }
            push(format!("CREATE ROLE {account}"));
        }
        Some(old) => {
            let mut words = Vec::new();
            if new.set_password {
                words.push(MYSQL_PASSWORD_MASK);
            }
            if new.login != old.login {
                words.push(if new.login {
                    "ACCOUNT UNLOCK"
                } else {
                    "ACCOUNT LOCK"
                });
            }
            if !words.is_empty() {
                if role_only {
                    return Err(invalid("A role has no password and cannot log in."));
                }
                push(format!("ALTER USER {account} {}", words.join(" ")));
            }
        }
    }
    let before: BTreeSet<&str> = old
        .map(|o| o.member_of.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let after: BTreeSet<&str> = new.member_of.iter().map(String::as_str).collect();
    for r in after.difference(&before) {
        push(format!("GRANT {} TO {account}", account_sql(d, r)?));
    }
    for r in before.difference(&after) {
        push(format!("REVOKE {} FROM {account}", account_sql(d, r)?));
    }
    Ok(out)
}
