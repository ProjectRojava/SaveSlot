//! The MySQL and MariaDB side of [`crate::admin`]: the same reads from `information_schema` and
//! `performance_schema`. A missing privilege, or a server that keeps no statistics, is a
//! [`Needs`] note beside whatever could be read, not an error.

use std::collections::HashMap;

use saveslot_core::{Cell, CoreError, EngineKind, ExecOptions, StatementOutcome};
use saveslot_model::{
    ActivityRow, AdminRead, BlockPair, Grant, Needs, RoleInfo, RoleMembership, SettingRow,
    StatementStat,
};

use crate::session::SessionHandle;

type Row = Vec<Cell>;

/// Access denied, in the forms these reads meet.
const DENIED: [&str; 5] = ["1044", "1095", "1142", "1143", "1227"];
/// `KILL` of another user's thread without the privilege.
const NOT_OWNER: &str = "1095";

fn text(r: &Row, i: usize) -> &str {
    r.get(i).and_then(Cell::as_str).unwrap_or("")
}

fn number(r: &Row, i: usize) -> f64 {
    text(r, i).parse().unwrap_or(0.0)
}

/// The server's error number, which the driver keeps in the detail line.
fn code(e: &saveslot_core::DbError) -> &str {
    e.detail
        .as_deref()
        .and_then(|d| d.strip_prefix("MySQL error "))
        .unwrap_or("")
}

fn denied(e: &CoreError) -> bool {
    matches!(e, CoreError::Db(d) if DENIED.contains(&code(d)))
}

fn note<T>(needs: Needs) -> AdminRead<T> {
    AdminRead {
        rows: Vec::new(),
        needs: Some(needs),
    }
}

impl SessionHandle {
    async fn read(&self, sql: &str) -> Result<Vec<Row>, CoreError> {
        Ok(self.query_params(sql, Vec::new()).await?.rows.clone())
    }

    async fn performance_schema_on(&self) -> Result<bool, CoreError> {
        let rows = self.read("SELECT @@performance_schema").await?;
        Ok(rows.first().is_some_and(|r| text(r, 0) == "1"))
    }

    /// Whether the account itself holds `PROCESS` (a privilege held only through a role does
    /// not show here, so ask only when nothing of another account is visible).
    async fn has_process(&self) -> Result<bool, CoreError> {
        let rows = self
            .read(
                "SELECT COUNT(*) FROM information_schema.USER_PRIVILEGES WHERE PRIVILEGE_TYPE = 'PROCESS' \
                 AND GRANTEE = CONCAT('''', LEFT(CURRENT_USER(), CHAR_LENGTH(CURRENT_USER()) \
                 - CHAR_LENGTH(SUBSTRING_INDEX(CURRENT_USER(), '@', -1)) - 1), '''@''', \
                 SUBSTRING_INDEX(CURRENT_USER(), '@', -1), '''')",
            )
            .await?;
        Ok(rows.first().is_some_and(|r| text(r, 0) != "0"))
    }

    pub(crate) async fn mysql_list_activity(&self) -> Result<AdminRead<ActivityRow>, CoreError> {
        let rows = self
            .read(
                "SELECT p.ID, COALESCE(p.DB, ''), p.USER, p.HOST, p.COMMAND, COALESCE(p.STATE, ''), p.TIME, \
                 COALESCE(p.INFO, ''), p.ID = CONNECTION_ID(), p.USER = SUBSTRING_INDEX(CURRENT_USER(), '@', 1) \
                 FROM information_schema.PROCESSLIST p WHERE p.COMMAND <> 'Daemon' \
                 ORDER BY p.TIME DESC LIMIT 500",
            )
            .await?;
        let others = rows.iter().any(|r| text(r, 9) != "1");
        let needs = (!others && !self.has_process().await?).then_some(Needs::Process);
        let own = self.own_connection_ids();
        let rows = rows
            .iter()
            .map(|r| {
                let this_session = text(r, 8) == "1";
                let own = this_session || text(r, 0).parse().is_ok_and(|id| own.contains(&id));
                ActivityRow {
                    id: text(r, 0).to_owned(),
                    database: text(r, 1).to_owned(),
                    user: text(r, 2).to_owned(),
                    application: if own {
                        "SaveSlot".to_owned()
                    } else {
                        String::new()
                    },
                    client: text(r, 3).to_owned(),
                    state: match text(r, 4) {
                        "Sleep" => "idle".to_owned(),
                        "Query" | "Execute" => "active".to_owned(),
                        other => other.to_lowercase(),
                    },
                    wait: text(r, 5).to_owned(),
                    transaction_start: String::new(),
                    query_start: String::new(),
                    duration_secs: text(r, 6).parse().ok(),
                    query: text(r, 7).to_owned(),
                    own,
                    this_session,
                    hidden: false,
                }
            })
            .collect();
        Ok(AdminRead { rows, needs })
    }

    pub(crate) async fn mysql_list_blocking(&self) -> Result<AdminRead<BlockPair>, CoreError> {
        let mariadb = self.info().engine == EngineKind::MariaDb;
        let (sql, missing) = if mariadb {
            (
                "SELECT DISTINCT r.trx_mysql_thread_id, b.trx_mysql_thread_id, \
                 REPLACE(COALESCE(l.lock_table, ''), '`', ''), COALESCE(l.lock_mode, '') \
                 FROM information_schema.INNODB_LOCK_WAITS w \
                 JOIN information_schema.INNODB_TRX r ON r.trx_id = w.requesting_trx_id \
                 JOIN information_schema.INNODB_TRX b ON b.trx_id = w.blocking_trx_id \
                 LEFT JOIN information_schema.INNODB_LOCKS l ON l.lock_id = w.requested_lock_id",
                Needs::Process,
            )
        } else {
            if !self.performance_schema_on().await? {
                return Ok(note(Needs::PerformanceSchemaOff));
            }
            (
                "SELECT DISTINCT w.PROCESSLIST_ID, b.PROCESSLIST_ID, \
                 CONCAT_WS('.', l.OBJECT_SCHEMA, l.OBJECT_NAME), COALESCE(l.LOCK_MODE, '') \
                 FROM performance_schema.data_lock_waits d \
                 JOIN performance_schema.threads w ON w.THREAD_ID = d.REQUESTING_THREAD_ID \
                 JOIN performance_schema.threads b ON b.THREAD_ID = d.BLOCKING_THREAD_ID \
                 LEFT JOIN performance_schema.data_locks l ON l.ENGINE = d.ENGINE \
                 AND l.ENGINE_LOCK_ID = d.REQUESTING_ENGINE_LOCK_ID",
                Needs::PerformanceSchema,
            )
        };
        let rows = match self.read(sql).await {
            Ok(rows) => rows,
            Err(e) if denied(&e) => return Ok(note(missing)),
            Err(e) => return Err(e),
        };
        // MariaDB shows an account without PROCESS an empty list, not an error.
        if mariadb && rows.is_empty() && !self.has_process().await? {
            return Ok(note(Needs::Process));
        }
        Ok(AdminRead {
            rows: rows
                .iter()
                .map(|r| BlockPair {
                    waiter: text(r, 0).to_owned(),
                    holder: text(r, 1).to_owned(),
                    relation: text(r, 2).to_owned(),
                    mode: text(r, 3).to_owned(),
                })
                .collect(),
            needs: None,
        })
    }

    pub(crate) async fn mysql_signal_session(
        &self,
        id: &str,
        terminate: bool,
    ) -> Result<bool, CoreError> {
        // Only a number may reach the statement.
        let id: u64 = id
            .parse()
            .map_err(|_| CoreError::Invalid(format!("{id} is not a connection id")))?;
        let what = if terminate { "CONNECTION" } else { "QUERY" };
        let done = self
            .execute(&format!("KILL {what} {id}"), ExecOptions::default())
            .await?;
        match done.outcome {
            StatementOutcome::Error(e) if code(&e) == NOT_OWNER => Ok(false),
            StatementOutcome::Error(e) => Err(CoreError::from(e)),
            _ => Ok(true),
        }
    }

    pub(crate) async fn mysql_list_settings(&self) -> Result<AdminRead<SettingRow>, CoreError> {
        if self.info().engine == EngineKind::MariaDb {
            let rows = self
                .read(
                    "SELECT LOWER(VARIABLE_NAME), GLOBAL_VALUE, SESSION_VALUE, GLOBAL_VALUE_ORIGIN, \
                     COALESCE(VARIABLE_COMMENT, '') FROM information_schema.SYSTEM_VARIABLES \
                     ORDER BY VARIABLE_NAME",
                )
                .await?;
            let rows = rows
                .iter()
                .map(|r| {
                    let owned = |i: usize| r.get(i).and_then(Cell::as_str).map(str::to_owned);
                    let (global, session) = (owned(1), owned(2));
                    let origin = text(r, 3);
                    setting(
                        text(r, 0),
                        global,
                        session.as_deref(),
                        origin.to_lowercase(),
                        text(r, 4),
                        origin != "COMPILE-TIME",
                    )
                })
                .collect();
            return Ok(AdminRead { rows, needs: None });
        }
        let global = self.read("SHOW GLOBAL VARIABLES").await?;
        let session: HashMap<String, String> = self
            .read("SHOW SESSION VARIABLES")
            .await?
            .iter()
            .map(|r| (text(r, 0).to_owned(), text(r, 1).to_owned()))
            .collect();
        // Where each value came from; every account may read it.
        let sources: HashMap<String, String> = self
            .read("SELECT VARIABLE_NAME, VARIABLE_SOURCE FROM performance_schema.variables_info")
            .await?
            .iter()
            .map(|r| (text(r, 0).to_owned(), text(r, 1).to_owned()))
            .collect();
        let rows = global
            .iter()
            .map(|r| {
                let name = text(r, 0);
                let source = sources.get(name);
                setting(
                    name,
                    r.get(1).and_then(Cell::as_str).map(str::to_owned),
                    session.get(name).map(String::as_str),
                    source.map_or_else(String::new, |s| s.to_lowercase()),
                    "",
                    source.is_some_and(|s| s != "COMPILED"),
                )
            })
            .collect();
        Ok(AdminRead { rows, needs: None })
    }

    pub(crate) async fn mysql_top_statements(&self) -> Result<AdminRead<StatementStat>, CoreError> {
        if !self.performance_schema_on().await? {
            return Ok(note(Needs::PerformanceSchemaOff));
        }
        // Timers are in picoseconds.
        let sql = "SELECT COALESCE(DIGEST_TEXT, ''), COALESCE(SCHEMA_NAME, ''), COUNT_STAR, \
             SUM_TIMER_WAIT / 1000000000, AVG_TIMER_WAIT / 1000000000, \
             SUM_ROWS_SENT + SUM_ROWS_AFFECTED, SUM_ROWS_EXAMINED \
             FROM performance_schema.events_statements_summary_by_digest \
             ORDER BY SUM_TIMER_WAIT DESC LIMIT 500";
        let rows = match self.read(sql).await {
            Ok(rows) => rows,
            Err(e) if denied(&e) => return Ok(note(Needs::PerformanceSchema)),
            Err(e) => return Err(e),
        };
        Ok(AdminRead {
            rows: rows
                .iter()
                .map(|r| StatementStat {
                    query: text(r, 0).to_owned(),
                    user: String::new(),
                    database: text(r, 1).to_owned(),
                    calls: number(r, 2),
                    total_ms: number(r, 3),
                    mean_ms: number(r, 4),
                    rows: number(r, 5),
                    extra: vec![("rows examined".into(), text(r, 6).to_owned())],
                    placeholders: text(r, 0).contains('?'),
                })
                .collect(),
            needs: None,
        })
    }
}

/// How a MySQL database grant is written (see `GrantsEditor::with_schema_form`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaGrantForm {
    /// `_` and `%` are wildcards unless escaped.
    pub escape: bool,
    /// Accounts already granted on the plain name.
    pub literal_for: Vec<String>,
}

impl SessionHandle {
    /// The server's accounts and roles, named `user@host` (`role@` for a MariaDB role).
    pub(crate) async fn mysql_list_roles(&self) -> Result<AdminRead<RoleInfo>, CoreError> {
        let accounts = self
            .on_mysql(|conn| {
                Box::pin(async move {
                    saveslot_mysql::list_accounts(conn)
                        .await
                        .map_err(CoreError::from)
                })
            })
            .await?;
        let saveslot_mysql::Accounts::Listed(accounts) = accounts else {
            return Ok(note(Needs::AccountTables));
        };
        let mariadb = self.info().engine == EngineKind::MariaDb;
        // Extras: without them the list is still true, only less detailed.
        let edges = if mariadb {
            "SELECT User, Host, Role, '', Admin_option FROM mysql.roles_mapping"
        } else {
            "SELECT TO_USER, TO_HOST, FROM_USER, FROM_HOST, WITH_ADMIN_OPTION FROM mysql.role_edges"
        };
        let edges = self.optional(edges).await?;
        let locked: Vec<String> = if mariadb {
            self.optional(
                "SELECT User, Host FROM mysql.global_priv \
                 WHERE JSON_VALUE(Priv, '$.account_locked') IN ('1', 'true')",
            )
            .await?
            .iter()
            .map(|r| format!("{}@{}", text(r, 0), text(r, 1)))
            .collect()
        } else {
            Vec::new()
        };
        let rows = accounts
            .into_iter()
            .map(|a| {
                let name = format!("{}@{}", a.user, a.host);
                let member_of = edges
                    .iter()
                    .filter(|r| text(r, 0) == a.user && text(r, 1) == a.host)
                    .map(|r| RoleMembership {
                        role: format!("{}@{}", text(r, 2), text(r, 3)),
                        admin_option: text(r, 4) == "Y",
                    })
                    .collect();
                RoleInfo {
                    login: !a.locked && !a.role && !locked.contains(&name),
                    member_of,
                    name,
                    ..RoleInfo::default()
                }
            })
            .collect();
        Ok(AdminRead { rows, needs: None })
    }

    /// Rows of a table only some accounts may read; none when this one may not.
    async fn optional(&self, sql: &str) -> Result<Vec<Row>, CoreError> {
        match self.read(sql).await {
            Err(e) if denied(&e) => Ok(Vec::new()),
            other => other,
        }
    }

    /// What accounts hold on a table or (`name` unset) on a database.
    pub(crate) async fn mysql_object_grants(
        &self,
        schema: &str,
        name: Option<&str>,
    ) -> Result<Vec<Grant>, CoreError> {
        let rows = match name {
            Some(table) => {
                self.query_params(
                    "SELECT GRANTEE, PRIVILEGE_TYPE, IS_GRANTABLE FROM information_schema.TABLE_PRIVILEGES \
                     WHERE TABLE_SCHEMA = $1 AND TABLE_NAME = $2",
                    vec![schema.to_owned(), table.to_owned()],
                )
                .await?
            }
            None => {
                self.query_params(
                    "SELECT GRANTEE, PRIVILEGE_TYPE, IS_GRANTABLE FROM information_schema.SCHEMA_PRIVILEGES \
                     WHERE TABLE_SCHEMA IN ($1, $2)",
                    vec![schema.to_owned(), escape_pattern(schema)],
                )
                .await?
            }
        };
        let mut out: Vec<Grant> = Vec::new();
        let mut push = |grantee: String, privilege: &str| {
            if !out
                .iter()
                .any(|g| g.grantee == grantee && g.privilege == privilege)
            {
                out.push(Grant {
                    grantee,
                    privilege: privilege.to_owned(),
                    grantable: false,
                    column: None,
                });
            }
        };
        for r in &rows.rows {
            let who = grantee(text(r, 0));
            if text(r, 2) == "YES" {
                push(who.clone(), "GRANT OPTION");
            }
            push(who, text(r, 1));
        }
        Ok(out)
    }

    /// How to write a grant on the database `schema`.
    pub async fn schema_grant_form(&self, schema: &str) -> Result<SchemaGrantForm, CoreError> {
        // MariaDB has no `partial_revokes`; there names are always patterns.
        let literal_names = self.info().engine == EngineKind::MySql
            && self
                .read("SELECT @@partial_revokes")
                .await?
                .first()
                .is_some_and(|r| text(r, 0) == "1");
        let literal_for = self
            .query_params(
                "SELECT DISTINCT GRANTEE FROM information_schema.SCHEMA_PRIVILEGES WHERE TABLE_SCHEMA = $1",
                vec![schema.to_owned()],
            )
            .await?
            .rows
            .iter()
            .map(|r| grantee(text(r, 0)))
            .collect();
        Ok(SchemaGrantForm {
            escape: !literal_names,
            literal_for,
        })
    }
}

/// `name` as a database grant stores it when its wildcards are escaped.
fn escape_pattern(name: &str) -> String {
    name.replace('_', "\\_").replace('%', "\\%")
}

/// `'u'@'h'`, as `information_schema` writes a grantee, as `u@h`; a MariaDB role (no host) as
/// `r@`.
fn grantee(written: &str) -> String {
    let inner = written
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(written);
    match inner.rsplit_once("'@'") {
        Some((user, host)) => format!("{user}@{host}"),
        None => format!("{inner}@"),
    }
}

fn setting(
    name: &str,
    global: Option<String>,
    session: Option<&str>,
    source: String,
    comment: &str,
    changed: bool,
) -> SettingRow {
    let differs = match (&global, session) {
        (Some(g), Some(s)) if g != s => Some(format!("In this session: {s}")),
        _ => None,
    };
    let description = [Some(comment.to_owned()).filter(|c| !c.is_empty()), differs]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    SettingRow {
        name: name.to_owned(),
        value: global.or_else(|| session.map(str::to_owned)),
        unit: String::new(),
        source,
        category: String::new(),
        description,
        pending_restart: false,
        changed,
    }
}

#[cfg(test)]
mod tests {
    use super::grantee;

    #[test]
    fn a_grantee_is_read_back_as_user_at_host() {
        assert_eq!(grantee("'bob'@'%'"), "bob@%");
        assert_eq!(grantee("'a@b'@'localhost'"), "a@b@localhost");
        assert_eq!(grantee("'r'@''"), "r@");
        assert_eq!(grantee("'r'"), "r@");
    }
}
