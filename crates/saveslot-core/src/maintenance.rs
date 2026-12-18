//! Maintenance statements (Phase 15q, ADR-077): `VACUUM`, `ANALYZE`, `REINDEX`, `REFRESH
//! MATERIALIZED VIEW`, and CockroachDB's `SPLIT AT` / `SCATTER`, written from a target, an action
//! and the options a form offers. Pure: the dialog shows the text, the task runs the same text.

use crate::sql::quote_ident;
use crate::{EngineKind, quote_literal};

/// What the action works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Table {
        schema: String,
        name: String,
    },
    MaterializedView {
        schema: String,
        name: String,
    },
    Index {
        schema: String,
        table: String,
        name: String,
    },
    Schema(String),
    Database(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VacuumOptions {
    pub full: bool,
    pub freeze: bool,
    pub analyze: bool,
    pub verbose: bool,
    /// PostgreSQL 12+.
    pub index_cleanup: Option<bool>,
    /// PostgreSQL 13+: workers for the index phase.
    pub parallel: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Vacuum(VacuumOptions),
    Analyze {
        verbose: bool,
    },
    Reindex {
        concurrently: bool,
    },
    Refresh {
        concurrently: bool,
    },
    /// CockroachDB: split the ranges of a table or index at these key values.
    SplitAt {
        values: Vec<String>,
    },
    Scatter,
}

/// One statement, with what the dialog tells the user about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    /// It cannot run in a transaction block, so it runs on a session of its own, in autocommit.
    pub alone: bool,
    /// What it locks, when that is more than a reader would expect.
    pub warning: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse<T>(m: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(m.into()))
}

/// The action kinds a target offers on an engine, in the order the dialog lists them. `Action`
/// values here carry default options.
pub fn offered(engine: EngineKind, target: &Target) -> Vec<Action> {
    use Action::*;
    let table = matches!(target, Target::Table { .. });
    match engine {
        EngineKind::Postgres => match target {
            Target::Table { .. } => vec![
                Vacuum(Default::default()),
                Analyze { verbose: false },
                Reindex {
                    concurrently: false,
                },
            ],
            Target::MaterializedView { .. } => vec![
                Refresh {
                    concurrently: false,
                },
                Vacuum(Default::default()),
                Analyze { verbose: false },
                Reindex {
                    concurrently: false,
                },
            ],
            Target::Index { .. } => vec![Reindex {
                concurrently: false,
            }],
            Target::Schema(_) => vec![Reindex {
                concurrently: false,
            }],
            Target::Database(_) => vec![
                Vacuum(Default::default()),
                Analyze { verbose: false },
                Reindex {
                    concurrently: false,
                },
            ],
        },
        EngineKind::Sqlite => match target {
            Target::Table { .. } => vec![
                Analyze { verbose: false },
                Reindex {
                    concurrently: false,
                },
            ],
            Target::Index { .. } => vec![Reindex {
                concurrently: false,
            }],
            Target::Schema(_) | Target::Database(_) => vec![
                Vacuum(Default::default()),
                Analyze { verbose: false },
                Reindex {
                    concurrently: false,
                },
            ],
            Target::MaterializedView { .. } => Vec::new(),
        },
        EngineKind::Cockroach if table => vec![
            Analyze { verbose: false },
            SplitAt { values: Vec::new() },
            Scatter,
        ],
        EngineKind::Cockroach => match target {
            Target::Index { .. } => vec![SplitAt { values: Vec::new() }, Scatter],
            _ => Vec::new(),
        },
        EngineKind::MySql | EngineKind::MariaDb => Vec::new(),
    }
}

fn q(name: &str) -> Result<String, Refusal> {
    quote_ident(name).map_err(|e| Refusal(e.to_string()))
}

fn qualified(schema: &str, name: &str) -> Result<String, Refusal> {
    Ok(format!("{}.{}", q(schema)?, q(name)?))
}

/// A key value for `SPLIT AT`: a number stays a number, anything else is a string literal the
/// server types by the column.
fn key_value(v: &str) -> String {
    let t = v.trim();
    if !t.is_empty() && t.parse::<f64>().is_ok() {
        t.to_owned()
    } else {
        quote_literal(t)
    }
}

/// The statement for `action` on `target`. `pg_major` is the server's major version where the
/// engine is PostgreSQL; `unique_index` says whether a materialised view has the unique index
/// `REFRESH … CONCURRENTLY` needs.
pub fn statement(
    engine: EngineKind,
    pg_major: Option<u32>,
    target: &Target,
    action: &Action,
    unique_index: bool,
) -> Result<Statement, Refusal> {
    let postgres = engine == EngineKind::Postgres;
    let major = pg_major.unwrap_or(0);
    let tx_free = |sql: String, warning| Statement {
        sql,
        alone: true,
        warning,
    };
    let plain = |sql: String| Statement {
        sql,
        alone: false,
        warning: None,
    };
    match (engine, action) {
        (EngineKind::Postgres, Action::Vacuum(o)) => {
            let mut opts = Vec::new();
            for (on, w) in [
                (o.full, "FULL"),
                (o.freeze, "FREEZE"),
                (o.analyze, "ANALYZE"),
                (o.verbose, "VERBOSE"),
            ] {
                if on {
                    opts.push(w.to_owned());
                }
            }
            if let Some(on) = o.index_cleanup {
                if major < 12 {
                    return refuse("INDEX_CLEANUP needs PostgreSQL 12 or newer.");
                }
                opts.push(format!("INDEX_CLEANUP {}", if on { "ON" } else { "OFF" }));
            }
            if let Some(n) = o.parallel {
                if major < 13 {
                    return refuse("PARALLEL needs PostgreSQL 13 or newer.");
                }
                if o.full {
                    return refuse("VACUUM FULL cannot run in parallel.");
                }
                opts.push(format!("PARALLEL {n}"));
            }
            let what = match target {
                Target::Table { schema, name } | Target::MaterializedView { schema, name } => {
                    format!(" {}", qualified(schema, name)?)
                }
                Target::Database(_) => String::new(),
                _ => {
                    return refuse(
                        "VACUUM works on a table, a materialized view or the whole database.",
                    );
                }
            };
            let options = if opts.is_empty() {
                String::new()
            } else {
                format!(" ({})", opts.join(", "))
            };
            let warning = (o.full && !matches!(target, Target::Database(_)))
                .then_some("VACUUM FULL rewrites the table under an ACCESS EXCLUSIVE lock: reads and writes wait until it is done, and it needs room for a second copy.")
                .or_else(|| o.full.then_some("VACUUM FULL of a whole database locks each table in turn and needs room for a second copy of each."));
            Ok(tx_free(format!("VACUUM{options}{what}"), warning))
        }
        (EngineKind::Postgres, Action::Analyze { verbose }) => {
            let v = if *verbose { " (VERBOSE)" } else { "" };
            let what = match target {
                Target::Table { schema, name } | Target::MaterializedView { schema, name } => {
                    format!(" {}", qualified(schema, name)?)
                }
                Target::Database(_) => String::new(),
                _ => {
                    return refuse(
                        "ANALYZE works on a table, a materialized view or the whole database.",
                    );
                }
            };
            Ok(plain(format!("ANALYZE{v}{what}")))
        }
        (EngineKind::Postgres, Action::Reindex { concurrently }) => {
            if *concurrently && major < 12 {
                return refuse("REINDEX CONCURRENTLY needs PostgreSQL 12 or newer.");
            }
            let (kind, name) = match target {
                Target::Table { schema, name } | Target::MaterializedView { schema, name } => {
                    ("TABLE", qualified(schema, name)?)
                }
                Target::Index { schema, name, .. } => ("INDEX", qualified(schema, name)?),
                Target::Schema(s) => ("SCHEMA", q(s)?),
                Target::Database(d) => ("DATABASE", q(d)?),
            };
            let c = if *concurrently { " CONCURRENTLY" } else { "" };
            let sql = format!("REINDEX {kind}{c} {name}");
            Ok(if *concurrently {
                tx_free(
                    sql,
                    Some(
                        "REINDEX CONCURRENTLY takes longer and cannot run in a transaction; a failed run can leave an invalid index behind that must be dropped.",
                    ),
                )
            } else {
                Statement {
                    sql,
                    alone: kind == "DATABASE" || kind == "SCHEMA",
                    warning: Some(
                        "REINDEX blocks writes to the table (an index rebuild blocks reads that use the index) until it finishes. Use CONCURRENTLY to avoid that.",
                    ),
                }
            })
        }
        (EngineKind::Postgres, Action::Refresh { concurrently }) => {
            let Target::MaterializedView { schema, name } = target else {
                return refuse("Only a materialized view can be refreshed.");
            };
            if *concurrently && !unique_index {
                return refuse(
                    "REFRESH … CONCURRENTLY needs a unique index on the materialized view. Create one, or refresh without CONCURRENTLY.",
                );
            }
            let c = if *concurrently { " CONCURRENTLY" } else { "" };
            Ok(Statement {
                sql: format!("REFRESH MATERIALIZED VIEW{c} {}", qualified(schema, name)?),
                alone: false,
                warning: (!*concurrently)
                    .then_some("A plain refresh locks the view against reads until it finishes."),
            })
        }
        (EngineKind::Sqlite, Action::Vacuum(o)) => {
            if o.full
                || o.freeze
                || o.analyze
                || o.verbose
                || o.index_cleanup.is_some()
                || o.parallel.is_some()
            {
                return refuse("SQLite's VACUUM has no options.");
            }
            let what = match target {
                Target::Schema(s) | Target::Database(s) if s != "main" => format!(" {}", q(s)?),
                Target::Schema(_) | Target::Database(_) => String::new(),
                _ => return refuse("SQLite's VACUUM works on a whole database file."),
            };
            Ok(tx_free(
                format!("VACUUM{what}"),
                Some(
                    "VACUUM rewrites the whole database file and needs free disk space up to its size.",
                ),
            ))
        }
        (EngineKind::Sqlite, Action::Analyze { .. } | Action::Reindex { .. }) => {
            let verb = if matches!(action, Action::Analyze { .. }) {
                "ANALYZE"
            } else {
                "REINDEX"
            };
            let what = match target {
                Target::Table { schema, name } | Target::Index { schema, name, .. } => {
                    format!(" {}", qualified(schema, name)?)
                }
                Target::Schema(s) | Target::Database(s) if s != "main" => format!(" {}", q(s)?),
                _ => String::new(),
            };
            Ok(plain(format!("{verb}{what}")))
        }
        (EngineKind::Cockroach, Action::Analyze { .. }) => match target {
            Target::Table { schema, name } => {
                Ok(plain(format!("ANALYZE {}", qualified(schema, name)?)))
            }
            _ => refuse("ANALYZE works on a table here."),
        },
        (EngineKind::Cockroach, Action::SplitAt { values }) => {
            if values.is_empty() {
                return refuse("Enter at least one key value to split at.");
            }
            let at = match target {
                Target::Table { schema, name } => {
                    format!("ALTER TABLE {}", qualified(schema, name)?)
                }
                Target::Index {
                    schema,
                    table,
                    name,
                } => format!("ALTER INDEX {}@{}", qualified(schema, table)?, q(name)?),
                _ => return refuse("SPLIT AT works on a table or an index."),
            };
            let rows = values
                .iter()
                .map(|v| format!("({})", key_value(v)))
                .collect::<Vec<_>>()
                .join(", ");
            Ok(plain(format!("{at} SPLIT AT VALUES {rows}")))
        }
        (EngineKind::Cockroach, Action::Scatter) => match target {
            Target::Table { schema, name } => Ok(plain(format!(
                "ALTER TABLE {} SCATTER",
                qualified(schema, name)?
            ))),
            Target::Index {
                schema,
                table,
                name,
            } => Ok(plain(format!(
                "ALTER INDEX {}@{} SCATTER",
                qualified(schema, table)?,
                q(name)?
            ))),
            _ => refuse("SCATTER works on a table or an index."),
        },
        _ => refuse(if postgres {
            "This action is not available here."
        } else {
            "This engine does not offer this action."
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EngineKind::*;

    fn t(n: &str) -> Target {
        Target::Table {
            schema: "app".into(),
            name: n.into(),
        }
    }

    fn sql(e: EngineKind, major: Option<u32>, target: &Target, a: Action) -> String {
        statement(e, major, target, &a, true).unwrap().sql
    }

    #[test]
    fn vacuum_options_follow_the_server_version() {
        let o = VacuumOptions {
            full: true,
            analyze: true,
            verbose: true,
            ..Default::default()
        };
        assert_eq!(
            sql(Postgres, Some(18), &t("o"), Action::Vacuum(o)),
            r#"VACUUM (FULL, ANALYZE, VERBOSE) "app"."o""#
        );
        let o = VacuumOptions {
            index_cleanup: Some(false),
            parallel: Some(4),
            ..Default::default()
        };
        assert_eq!(
            sql(Postgres, Some(16), &t("o"), Action::Vacuum(o.clone())),
            r#"VACUUM (INDEX_CLEANUP OFF, PARALLEL 4) "app"."o""#
        );
        assert!(statement(Postgres, Some(12), &t("o"), &Action::Vacuum(o), true).is_err());
        let full_parallel = VacuumOptions {
            full: true,
            parallel: Some(2),
            ..Default::default()
        };
        assert!(
            statement(
                Postgres,
                Some(16),
                &t("o"),
                &Action::Vacuum(full_parallel),
                true
            )
            .is_err()
        );
        assert_eq!(
            sql(
                Postgres,
                Some(16),
                &Target::Database("d".into()),
                Action::Vacuum(Default::default())
            ),
            "VACUUM"
        );
    }

    #[test]
    fn vacuum_and_concurrent_reindex_run_alone_and_full_vacuum_warns() {
        let full = statement(
            Postgres,
            Some(16),
            &t("o"),
            &Action::Vacuum(VacuumOptions {
                full: true,
                ..Default::default()
            }),
            true,
        )
        .unwrap();
        assert!(full.alone && full.warning.is_some_and(|w| w.contains("ACCESS EXCLUSIVE")));
        let plain = statement(
            Postgres,
            Some(16),
            &t("o"),
            &Action::Vacuum(Default::default()),
            true,
        )
        .unwrap();
        assert!(plain.alone && plain.warning.is_none());
        let c = statement(
            Postgres,
            Some(16),
            &t("o"),
            &Action::Reindex { concurrently: true },
            true,
        )
        .unwrap();
        assert_eq!(c.sql, r#"REINDEX TABLE CONCURRENTLY "app"."o""#);
        assert!(c.alone);
        let n = statement(
            Postgres,
            Some(16),
            &t("o"),
            &Action::Reindex {
                concurrently: false,
            },
            true,
        )
        .unwrap();
        assert!(!n.alone && n.warning.is_some_and(|w| w.contains("blocks writes")));
        assert!(
            statement(
                Postgres,
                Some(11),
                &t("o"),
                &Action::Reindex { concurrently: true },
                true
            )
            .is_err()
        );
    }

    #[test]
    fn analyze_reindex_and_refresh_name_their_targets() {
        assert_eq!(
            sql(
                Postgres,
                Some(16),
                &t("o"),
                Action::Analyze { verbose: true }
            ),
            r#"ANALYZE (VERBOSE) "app"."o""#
        );
        let idx = Target::Index {
            schema: "app".into(),
            table: "o".into(),
            name: "o_pkey".into(),
        };
        assert_eq!(
            sql(
                Postgres,
                Some(16),
                &idx,
                Action::Reindex {
                    concurrently: false
                }
            ),
            r#"REINDEX INDEX "app"."o_pkey""#
        );
        assert_eq!(
            sql(
                Postgres,
                Some(16),
                &Target::Schema("app".into()),
                Action::Reindex {
                    concurrently: false
                }
            ),
            r#"REINDEX SCHEMA "app""#
        );
        let mv = Target::MaterializedView {
            schema: "app".into(),
            name: "m".into(),
        };
        assert_eq!(
            sql(
                Postgres,
                Some(16),
                &mv,
                Action::Refresh { concurrently: true }
            ),
            r#"REFRESH MATERIALIZED VIEW CONCURRENTLY "app"."m""#
        );
        let no_index = statement(
            Postgres,
            Some(16),
            &mv,
            &Action::Refresh { concurrently: true },
            false,
        )
        .unwrap_err();
        assert!(no_index.0.contains("unique index"));
        assert!(
            statement(
                Postgres,
                Some(16),
                &t("o"),
                &Action::Refresh {
                    concurrently: false
                },
                true
            )
            .is_err()
        );
    }

    #[test]
    fn sqlite_has_vacuum_analyze_and_reindex_only() {
        assert_eq!(
            sql(
                Sqlite,
                None,
                &Target::Database("main".into()),
                Action::Vacuum(Default::default())
            ),
            "VACUUM"
        );
        assert_eq!(
            sql(
                Sqlite,
                None,
                &Target::Schema("aux".into()),
                Action::Vacuum(Default::default())
            ),
            r#"VACUUM "aux""#
        );
        assert_eq!(
            sql(
                Sqlite,
                None,
                &Target::Table {
                    schema: "main".into(),
                    name: "t".into()
                },
                Action::Analyze { verbose: false }
            ),
            r#"ANALYZE "main"."t""#
        );
        assert!(
            statement(
                Sqlite,
                None,
                &t("o"),
                &Action::Vacuum(VacuumOptions {
                    full: true,
                    ..Default::default()
                }),
                true
            )
            .is_err()
        );
        assert!(statement(Sqlite, None, &t("o"), &Action::Scatter, true).is_err());
    }

    #[test]
    fn cockroach_splits_with_typed_values_and_scatters() {
        let a = Action::SplitAt {
            values: vec!["10".into(), "o'brien".into(), "2.5".into()],
        };
        assert_eq!(
            sql(Cockroach, None, &t("o"), a.clone()),
            r#"ALTER TABLE "app"."o" SPLIT AT VALUES (10), ('o''brien'), (2.5)"#
        );
        let idx = Target::Index {
            schema: "app".into(),
            table: "o".into(),
            name: "o_i".into(),
        };
        assert_eq!(
            sql(Cockroach, None, &idx, a),
            r#"ALTER INDEX "app"."o"@"o_i" SPLIT AT VALUES (10), ('o''brien'), (2.5)"#
        );
        assert_eq!(
            sql(Cockroach, None, &t("o"), Action::Scatter),
            r#"ALTER TABLE "app"."o" SCATTER"#
        );
        assert_eq!(
            sql(Cockroach, None, &t("o"), Action::Analyze { verbose: false }),
            r#"ANALYZE "app"."o""#
        );
        assert!(
            statement(
                Cockroach,
                None,
                &t("o"),
                &Action::SplitAt { values: vec![] },
                true
            )
            .is_err()
        );
        assert!(
            statement(
                Cockroach,
                None,
                &t("o"),
                &Action::Vacuum(Default::default()),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn what_each_engine_offers_is_what_it_can_generate() {
        for e in [Postgres, Cockroach, Sqlite] {
            for target in [
                t("o"),
                Target::Schema("app".into()),
                Target::Database("main".into()),
            ] {
                for a in offered(e, &target) {
                    let r = statement(e, Some(18), &target, &a, true);
                    // A default action may need input (split values) but never "not available".
                    if let Err(Refusal(m)) = r {
                        assert!(m.contains("key value"), "{e:?} {target:?} {a:?}: {m}");
                    }
                }
            }
        }
        assert!(offered(MySql, &t("o")).is_empty());
    }

    #[test]
    fn a_name_that_cannot_be_quoted_is_refused() {
        let bad = Target::Table {
            schema: "a".into(),
            name: "b\0c".into(),
        };
        assert!(
            statement(
                Postgres,
                Some(16),
                &bad,
                &Action::Analyze { verbose: false },
                true
            )
            .is_err()
        );
    }
}
