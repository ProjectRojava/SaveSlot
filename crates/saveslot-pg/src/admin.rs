//! Live administration reads (Phase 15n–15p, ADR-076): sessions, locks, settings, statement
//! statistics and roles of a PostgreSQL-wire server. Nothing is cached; a missing privilege is a
//! [`Needs`] note beside whatever could be read, not an error.

use saveslot_core::{CoreError, EngineKind};
use saveslot_model::{
    ActivityRow, AdminRead, BlockPair, Needs, RoleInfo, RoleMembership, SettingRow, StatementStat,
    needs_message,
};

use crate::session::SessionHandle;

type Row = Vec<saveslot_core::Cell>;

fn text(r: &Row, i: usize) -> &str {
    r.get(i).and_then(|c| c.as_str()).unwrap_or("")
}

fn flag(r: &Row, i: usize) -> bool {
    matches!(text(r, i), "true" | "t")
}

fn number(r: &Row, i: usize) -> f64 {
    text(r, i).parse().unwrap_or(0.0)
}

/// SQLSTATE `42501`: insufficient privilege.
/// A statement that ran but failed is an error here: `execute` reports it in the result.
fn finished(done: saveslot_core::ExecResult) -> Result<(), CoreError> {
    match done.outcome {
        saveslot_core::StatementOutcome::Error(e) => Err(CoreError::from(e)),
        _ => Ok(()),
    }
}

fn denied(e: &CoreError) -> bool {
    matches!(e, CoreError::Db(d) if d.sqlstate == "42501")
}

impl SessionHandle {
    fn admin_engine(&self) -> EngineKind {
        self.info().engine
    }

    fn mysql_family(&self) -> bool {
        matches!(self.admin_engine(), EngineKind::MySql | EngineKind::MariaDb)
    }

    /// What a refused [`signal_session`](Self::signal_session) lacks.
    pub fn signal_needs(&self) -> Needs {
        if self.mysql_family() {
            Needs::ConnectionAdmin
        } else {
            Needs::SignalBackend
        }
    }

    /// The server's sessions, longest running first. Other users' sessions may come back with
    /// their details hidden (S31).
    pub async fn list_activity(&self) -> Result<AdminRead<ActivityRow>, CoreError> {
        if self.mysql_family() {
            return self.mysql_list_activity().await;
        }
        let sql = match self.admin_engine() {
            EngineKind::Cockroach => {
                "SELECT session_id, '', user_name, application_name, client_address, status, '', '', \
                 coalesce(active_query_start::text, ''), \
                 coalesce(extract(epoch from now() - coalesce(active_query_start, session_start))::text, ''), \
                 coalesce(nullif(active_queries, ''), last_active_query, ''), \
                 (application_name = current_setting('application_name'))::text, \
                 (session_id = (SELECT session_id FROM [SHOW session_id]))::text, 'false' \
                 FROM crdb_internal.cluster_sessions WHERE session_end IS NULL \
                 ORDER BY 10 DESC NULLS LAST LIMIT 500"
            }
            _ => {
                "SELECT pid::text, coalesce(datname, ''), coalesce(usename, ''), coalesce(application_name, ''), \
                 coalesce(client_addr::text, ''), coalesce(state, ''), concat_ws(':', wait_event_type, wait_event), \
                 coalesce(xact_start::text, ''), coalesce(query_start::text, ''), \
                 coalesce(extract(epoch from now() - coalesce(query_start, backend_start))::text, ''), \
                 coalesce(query, ''), (application_name = current_setting('application_name'))::text, \
                 (pid = pg_backend_pid())::text, \
                 (state IS NULL AND pid <> pg_backend_pid() OR query = '<insufficient privilege>')::text \
                 FROM pg_stat_activity WHERE backend_type = 'client backend' \
                 ORDER BY 10 DESC NULLS LAST LIMIT 500"
            }
        };
        let rs = match self.query_params(sql, Vec::new()).await {
            Ok(rs) => rs,
            Err(e) if denied(&e) => {
                return Ok(AdminRead {
                    rows: Vec::new(),
                    needs: Some(Needs::ViewActivity),
                });
            }
            Err(e) => return Err(e),
        };
        let rows: Vec<ActivityRow> = rs
            .rows
            .iter()
            .map(|r| ActivityRow {
                id: text(r, 0).to_owned(),
                database: text(r, 1).to_owned(),
                user: text(r, 2).to_owned(),
                application: text(r, 3).to_owned(),
                client: text(r, 4).to_owned(),
                state: text(r, 5).to_owned(),
                wait: text(r, 6).to_owned(),
                transaction_start: text(r, 7).to_owned(),
                query_start: text(r, 8).to_owned(),
                duration_secs: text(r, 9).parse().ok(),
                query: text(r, 10).to_owned(),
                own: flag(r, 11),
                this_session: flag(r, 12),
                hidden: flag(r, 13),
            })
            .collect();
        let needs = rows
            .iter()
            .any(|r| r.hidden)
            .then_some(match self.admin_engine() {
                EngineKind::Cockroach => Needs::ViewActivity,
                _ => Needs::ReadAllStats,
            });
        Ok(AdminRead { rows, needs })
    }

    /// Who waits for whom, one pair per waiting lock.
    pub async fn list_blocking(&self) -> Result<AdminRead<BlockPair>, CoreError> {
        if self.mysql_family() {
            return self.mysql_list_blocking().await;
        }
        let sql = match self.admin_engine() {
            EngineKind::Cockroach => {
                "SELECT tw.session_id, th.session_id, coalesce(w.database_name || '.' || w.table_name, ''), coalesce(w.lock_strength, '') \
                 FROM crdb_internal.cluster_locks w \
                 JOIN crdb_internal.cluster_locks h ON h.range_id = w.range_id AND h.lock_key = w.lock_key AND h.granted AND NOT w.granted \
                 JOIN crdb_internal.cluster_transactions tw ON tw.id = w.txn_id \
                 JOIN crdb_internal.cluster_transactions th ON th.id = h.txn_id \
                 WHERE tw.session_id <> th.session_id"
            }
            _ => {
                "SELECT w.pid::text, b.pid::text, coalesce(c.relname, l.locktype, ''), coalesce(l.mode, '') \
                 FROM pg_stat_activity w \
                 CROSS JOIN LATERAL unnest(pg_blocking_pids(w.pid)) AS b(pid) \
                 LEFT JOIN LATERAL (SELECT * FROM pg_locks l WHERE l.pid = w.pid AND NOT l.granted LIMIT 1) l ON true \
                 LEFT JOIN pg_class c ON c.oid = l.relation"
            }
        };
        match self.query_params(sql, Vec::new()).await {
            Ok(rs) => Ok(AdminRead {
                rows: rs
                    .rows
                    .iter()
                    .map(|r| BlockPair {
                        waiter: text(r, 0).to_owned(),
                        holder: text(r, 1).to_owned(),
                        relation: text(r, 2).to_owned(),
                        mode: text(r, 3).to_owned(),
                    })
                    .collect(),
                needs: None,
            }),
            Err(e) if denied(&e) => Ok(AdminRead {
                rows: Vec::new(),
                needs: Some(Needs::ViewActivity),
            }),
            Err(e) => Err(e),
        }
    }

    /// Cancel the running query of a session (`terminate` ends the session). The result says
    /// whether the server did it; `false` is "not a backend" or "not allowed", not an error.
    pub async fn signal_session(&self, id: &str, terminate: bool) -> Result<bool, CoreError> {
        if self.mysql_family() {
            return self.mysql_signal_session(id, terminate).await;
        }
        match self.admin_engine() {
            EngineKind::Cockroach => {
                // A session id is hex; nothing else may reach the statement.
                if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(CoreError::Invalid(format!("{id} is not a session id")));
                }
                let sql = if terminate {
                    format!("CANCEL SESSION '{id}'")
                } else {
                    format!(
                        "CANCEL QUERIES SELECT query_id FROM [SHOW CLUSTER QUERIES] WHERE session_id = '{id}'"
                    )
                };
                let done = self
                    .execute(&sql, saveslot_core::ExecOptions::default())
                    .await?;
                finished(done)?;
                Ok(true)
            }
            _ => {
                let pid: i32 = id
                    .parse()
                    .map_err(|_| CoreError::Invalid(format!("{id} is not a process id")))?;
                let f = if terminate {
                    "pg_terminate_backend"
                } else {
                    "pg_cancel_backend"
                };
                match self
                    .query_params(
                        &format!("SELECT {f}($1::text::int)::text"),
                        vec![pid.to_string()],
                    )
                    .await
                {
                    Ok(rs) => Ok(rs.rows.first().is_some_and(|r| flag(r, 0))),
                    Err(e) if denied(&e) => Ok(false),
                    Err(e) => Err(e),
                }
            }
        }
    }

    pub async fn list_settings(&self) -> Result<AdminRead<SettingRow>, CoreError> {
        if self.mysql_family() {
            return self.mysql_list_settings().await;
        }
        let (sql, cockroach) = match self.admin_engine() {
            EngineKind::Cockroach => (
                "SELECT variable, value, '', 'cluster', setting_type, description, 'false', (value <> default_value)::text \
                 FROM [SHOW ALL CLUSTER SETTINGS] ORDER BY variable",
                true,
            ),
            _ => (
                "SELECT name, setting, coalesce(unit, ''), source, category, short_desc, pending_restart::text, (source <> 'default')::text \
                 FROM pg_settings ORDER BY category, name",
                false,
            ),
        };
        let rs = match self.query_params(sql, Vec::new()).await {
            Ok(rs) => rs,
            Err(e) if denied(&e) => {
                return Ok(AdminRead {
                    rows: Vec::new(),
                    needs: Some(Needs::ViewClusterSetting),
                });
            }
            Err(e) => return Err(e),
        };
        let rows: Vec<SettingRow> = rs
            .rows
            .iter()
            .map(|r| SettingRow {
                name: text(r, 0).to_owned(),
                value: r.get(1).and_then(|c| c.as_str()).map(str::to_owned),
                unit: text(r, 2).to_owned(),
                source: text(r, 3).to_owned(),
                category: text(r, 4).to_owned(),
                description: text(r, 5).to_owned(),
                pending_restart: flag(r, 6),
                changed: flag(r, 7),
            })
            .collect();
        let needs = (!cockroach && rows.iter().any(|r| r.value.is_none()))
            .then_some(Needs::ReadAllSettings);
        Ok(AdminRead { rows, needs })
    }

    /// The statements that cost the most. PostgreSQL needs `pg_stat_statements` loaded and
    /// created; without it the answer is the "how to enable" note, never a change.
    pub async fn top_statements(&self) -> Result<AdminRead<StatementStat>, CoreError> {
        if self.mysql_family() {
            return self.mysql_top_statements().await;
        }
        match self.admin_engine() {
            EngineKind::Cockroach => {
                let sql = "SELECT query, coalesce(max(app_name), ''), database, \
                    sum((statistics->'statistics'->>'cnt')::FLOAT8)::text, \
                    (sum((statistics->'statistics'->'svcLat'->>'mean')::FLOAT8 * (statistics->'statistics'->>'cnt')::FLOAT8) * 1000)::text, \
                    coalesce(sum((statistics->'statistics'->'rowsRead'->>'mean')::FLOAT8 * (statistics->'statistics'->>'cnt')::FLOAT8), 0)::text, \
                    coalesce(max((statistics->'statistics'->>'maxRetries')::FLOAT8), 0)::text \
                    FROM crdb_internal.statement_statistics GROUP BY query, database \
                    ORDER BY 5 DESC NULLS LAST LIMIT 500";
                match self.query_params(sql, Vec::new()).await {
                    Ok(rs) => Ok(AdminRead {
                        rows: rs
                            .rows
                            .iter()
                            .map(|r| {
                                let (calls, total) = (number(r, 3), number(r, 4));
                                StatementStat {
                                    query: text(r, 0).to_owned(),
                                    user: text(r, 1).to_owned(),
                                    database: text(r, 2).to_owned(),
                                    calls,
                                    total_ms: total,
                                    mean_ms: if calls > 0.0 { total / calls } else { 0.0 },
                                    rows: number(r, 5),
                                    extra: vec![("max retries".into(), text(r, 6).to_owned())],
                                    placeholders: false,
                                }
                            })
                            .collect(),
                        needs: None,
                    }),
                    Err(e) if denied(&e) => Ok(AdminRead {
                        rows: Vec::new(),
                        needs: Some(Needs::ViewActivity),
                    }),
                    Err(e) => Err(e),
                }
            }
            _ => {
                let sql = "SELECT s.query, coalesce(r.rolname, ''), coalesce(d.datname, ''), s.calls::text, \
                    s.total_exec_time::text, s.mean_exec_time::text, s.rows::text, s.shared_blks_hit::text, s.shared_blks_read::text \
                    FROM pg_stat_statements s LEFT JOIN pg_roles r ON r.oid = s.userid LEFT JOIN pg_database d ON d.oid = s.dbid \
                    ORDER BY s.total_exec_time DESC LIMIT 500";
                match self.query_params(sql, Vec::new()).await {
                    Ok(rs) => Ok(AdminRead {
                        rows: rs
                            .rows
                            .iter()
                            .map(|r| StatementStat {
                                query: text(r, 0).to_owned(),
                                user: text(r, 1).to_owned(),
                                database: text(r, 2).to_owned(),
                                calls: number(r, 3),
                                total_ms: number(r, 4),
                                mean_ms: number(r, 5),
                                rows: number(r, 6),
                                extra: vec![
                                    ("shared hit".into(), text(r, 7).to_owned()),
                                    ("shared read".into(), text(r, 8).to_owned()),
                                ],
                                placeholders: false,
                            })
                            .collect(),
                        needs: None,
                    }),
                    // 42P01: the view does not exist (extension not created); 55000: not preloaded.
                    Err(CoreError::Db(d)) if matches!(d.sqlstate.as_str(), "42P01" | "55000") => {
                        Ok(AdminRead {
                            rows: Vec::new(),
                            needs: Some(Needs::StatementStatsExtension),
                        })
                    }
                    Err(e) if denied(&e) => Ok(AdminRead {
                        rows: Vec::new(),
                        needs: Some(Needs::ReadAllStats),
                    }),
                    Err(e) => Err(e),
                }
            }
        }
    }

    /// [`list_roles`](Self::list_roles) for a view: a missing privilege is a note, not an error.
    pub async fn role_overview(&self) -> Result<AdminRead<RoleInfo>, CoreError> {
        if self.mysql_family() {
            return self.mysql_list_roles().await;
        }
        Ok(AdminRead {
            rows: self.list_roles().await?,
            needs: None,
        })
    }

    /// Roles with their attributes and memberships.
    pub async fn list_roles(&self) -> Result<Vec<RoleInfo>, CoreError> {
        if self.mysql_family() {
            let read = self.mysql_list_roles().await?;
            return match read.needs {
                Some(needs) => Err(CoreError::Invalid(needs_message(needs).to_owned())),
                None => Ok(read.rows),
            };
        }
        let sql = "SELECT r.rolname, r.rolcanlogin::text, r.rolsuper::text, r.rolcreaterole::text, r.rolcreatedb::text, \
            r.rolreplication::text, r.rolbypassrls::text, r.rolconnlimit::text, coalesce(r.rolvaliduntil::text, ''), \
            coalesce((SELECT string_agg(g.rolname || ':' || m.admin_option::text, ',' ORDER BY g.rolname) \
                      FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid), '') \
            FROM pg_roles r ORDER BY r.rolname";
        let rs = self.query_params(sql, Vec::new()).await?;
        Ok(rs
            .rows
            .iter()
            .map(|r| RoleInfo {
                name: text(r, 0).to_owned(),
                login: flag(r, 1),
                superuser: flag(r, 2),
                create_role: flag(r, 3),
                create_db: flag(r, 4),
                replication: flag(r, 5),
                bypass_rls: flag(r, 6),
                connection_limit: text(r, 7).parse().ok().filter(|n: &i64| *n >= 0),
                valid_until: Some(text(r, 8).to_owned()).filter(|s| !s.is_empty()),
                member_of: text(r, 9)
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .filter_map(|m| m.split_once(':'))
                    .map(|(role, admin)| RoleMembership {
                        role: role.to_owned(),
                        admin_option: admin == "true" || admin == "t",
                    })
                    .collect(),
            })
            .collect())
    }

    /// What `role` can do with a table or view, through its memberships: one `(privilege,
    /// allowed)` pair per privilege.
    pub async fn effective_table_privileges(
        &self,
        role: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<(String, bool)>, CoreError> {
        let sql = "SELECT p, has_table_privilege($1, quote_ident($2) || '.' || quote_ident($3), p)::text \
            FROM unnest(ARRAY['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE', 'REFERENCES', 'TRIGGER']) AS p";
        let rs = self
            .query_params(
                sql,
                vec![role.to_owned(), schema.to_owned(), table.to_owned()],
            )
            .await?;
        Ok(rs
            .rows
            .iter()
            .map(|r| (text(r, 0).to_owned(), flag(r, 1)))
            .collect())
    }
}

impl SessionHandle {
    /// The privileges given on a relation or sequence (`name` set) or a schema (`name` unset),
    /// owner and `PUBLIC` included, as the server's access list holds them. With `columns`,
    /// column privileges follow (PostgreSQL).
    pub async fn object_grants(
        &self,
        schema: &str,
        name: Option<&str>,
        columns: bool,
    ) -> Result<Vec<saveslot_model::Grant>, CoreError> {
        if self.mysql_family() {
            return self.mysql_object_grants(schema, name).await;
        }
        let (sql, params) = match name {
            Some(n) => (
                "SELECT coalesce(g.rolname, 'PUBLIC'), a.privilege_type, a.is_grantable::text, '' \
                 FROM pg_class c CROSS JOIN LATERAL aclexplode(c.relacl) a LEFT JOIN pg_roles g ON g.oid = a.grantee \
                 WHERE c.oid = to_regclass(quote_ident($1) || '.' || quote_ident($2)) \
                 UNION ALL \
                 SELECT coalesce(g.rolname, 'PUBLIC'), a.privilege_type, a.is_grantable::text, att.attname \
                 FROM pg_attribute att CROSS JOIN LATERAL aclexplode(att.attacl) a LEFT JOIN pg_roles g ON g.oid = a.grantee \
                 WHERE $3 = 'true' AND att.attrelid = to_regclass(quote_ident($1) || '.' || quote_ident($2)) AND att.attacl IS NOT NULL",
                vec![schema.to_owned(), n.to_owned(), columns.to_string()],
            ),
            None => (
                "SELECT coalesce(g.rolname, 'PUBLIC'), a.privilege_type, a.is_grantable::text, '' \
                 FROM pg_namespace n CROSS JOIN LATERAL aclexplode(n.nspacl) a LEFT JOIN pg_roles g ON g.oid = a.grantee \
                 WHERE n.nspname = $1",
                vec![schema.to_owned()],
            ),
        };
        let rs = self.query_params(sql, params).await?;
        Ok(rs
            .rows
            .iter()
            .map(|r| saveslot_model::Grant {
                grantee: text(r, 0).to_owned(),
                privilege: text(r, 1).to_owned(),
                grantable: flag(r, 2),
                column: Some(text(r, 3).to_owned()).filter(|c| !c.is_empty()),
            })
            .collect())
    }

    /// Whether a relation has a unique index on all rows (what `REFRESH … CONCURRENTLY` needs).
    pub async fn has_unique_index(&self, schema: &str, name: &str) -> Result<bool, CoreError> {
        let rs = self
            .query_params(
                "SELECT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = to_regclass(quote_ident($1) || '.' || quote_ident($2)) \
                 AND i.indisunique AND i.indisvalid AND i.indpred IS NULL AND i.indexprs IS NULL)::text",
                vec![schema.to_owned(), name.to_owned()],
            )
            .await?;
        Ok(rs.rows.first().is_some_and(|r| flag(r, 0)))
    }

    /// The default privileges of every role (`pg_default_acl`; the same catalog on CockroachDB).
    pub async fn list_default_privileges(
        &self,
    ) -> Result<Vec<saveslot_model::DefaultPrivilege>, CoreError> {
        let sql = "SELECT r.rolname, coalesce(n.nspname, ''), d.defaclobjtype::text, coalesce(g.rolname, 'PUBLIC'), \
            a.privilege_type, a.is_grantable::text \
            FROM pg_default_acl d JOIN pg_roles r ON r.oid = d.defaclrole \
            LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace \
            CROSS JOIN LATERAL aclexplode(d.defaclacl) a LEFT JOIN pg_roles g ON g.oid = a.grantee \
            ORDER BY 1, 2, 3, 4, 5";
        let rs = self.query_params(sql, Vec::new()).await?;
        Ok(rs
            .rows
            .iter()
            .filter_map(|r| {
                Some(saveslot_model::DefaultPrivilege {
                    role: text(r, 0).to_owned(),
                    schema: Some(text(r, 1).to_owned()).filter(|s| !s.is_empty()),
                    kind: saveslot_model::DefaultKind::from_letter(text(r, 2))?,
                    grantee: text(r, 3).to_owned(),
                    privilege: text(r, 4).to_owned(),
                    grantable: flag(r, 5),
                })
            })
            .collect())
    }

    /// Give a role a password. The server receives a SCRAM-SHA-256 verifier computed here, so the
    /// plain password never reaches its logs (ADR-076). Returns nothing of the password; the
    /// statement is run directly, never through history.
    pub async fn set_role_password(&self, role: &str, password: &str) -> Result<(), CoreError> {
        let quoted = saveslot_core::dialect_for(self.admin_engine())
            .quote_ident(role)
            .map_err(|e| CoreError::Invalid(e.to_string()))?;
        let verifier = scram_verifier(password);
        let done = self
            .execute(
                &format!(
                    "ALTER ROLE {quoted} PASSWORD {}",
                    saveslot_core::quote_literal(&verifier)
                ),
                saveslot_core::ExecOptions::default(),
            )
            .await?;
        // The server's refusal (insecure CockroachDB nodes refuse passwords) must not look like
        // success, and its text must not echo the verifier.
        finished(done).map_err(|e| match e {
            CoreError::Db(mut d) => {
                d.message = d.message.replace(&verifier, "***");
                CoreError::Db(d)
            }
            other => other,
        })
    }
}

/// The SCRAM-SHA-256 verifier of a password (`SCRAM-SHA-256$4096:salt$stored:server`), with a
/// fresh random salt.
pub fn scram_verifier(password: &str) -> String {
    postgres_protocol::password::scram_sha_256(password.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verifier_has_the_scram_shape_and_never_contains_the_password() {
        let v = scram_verifier("correct horse battery staple");
        let parts: Vec<&str> = v.split('$').collect();
        assert_eq!(parts.len(), 3, "{v}");
        assert_eq!(parts[0], "SCRAM-SHA-256");
        assert!(parts[1].starts_with("4096:"));
        assert!(parts[2].contains(':'));
        assert!(!v.contains("horse"));
        // A fresh salt every time.
        assert_ne!(v, scram_verifier("correct horse battery staple"));
    }
}
