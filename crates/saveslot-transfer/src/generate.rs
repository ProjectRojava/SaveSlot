//! Filling tables with test rows (Phase 13j, GR-16). The rows come from
//! `saveslot_core::test_data::RowGenerator` and go through the import load path
//! ([`copy_stream`] into a `Loader`), so each table loads in one transaction with the engine's
//! fastest insert, and the first refused row stops and rolls it back.
//!
//! Before a table is generated its sequences continue after the current maximum and each foreign
//! key samples existing referenced keys. Tables of one run go in the order given (the caller
//! orders them by foreign keys), each committed before the next is prepared, so a child table
//! references the rows just generated for its parent.

use std::collections::HashMap;

use saveslot_core::load::{LoadColumn, LoadSpec, LoadTarget};
use saveslot_core::test_data::{
    Generator, RowGenerator, TablePlan, fk_order, max_sql, plan_table, resolve_sequence,
    sample_keys_sql,
};
use saveslot_core::{Cell, ColumnMeta, CoreError, ExecOptions, StatementOutcome, StreamEvent};
use saveslot_pg::SessionHandle;

use crate::copy::copy_stream;
use crate::error::TransferError;
use crate::pipeline::{BATCH_ROWS, Control, RowSource};
use crate::policy::ErrorPolicy;

/// One table of a run.
#[derive(Debug, Clone)]
pub struct GenerateJob {
    pub plan: TablePlan,
    pub rows: u64,
    pub seed: u64,
}

/// Sampled referenced keys per foreign key (by index into the plan's `foreign_keys`).
pub type KeyPools = HashMap<usize, Vec<Vec<String>>>;

/// Resolve `plan`'s open sequences against the table and sample the keys its foreign keys
/// reference.
pub async fn prepare(session: &SessionHandle, plan: &mut TablePlan) -> Result<KeyPools, CoreError> {
    let engine = session.info().engine;
    for c in &mut plan.columns {
        if matches!(c.generator, Generator::Sequence { start: None, .. }) {
            let sql = max_sql(engine, &plan.schema, &plan.table, &c.name)?;
            let rows = query(session, &sql).await?;
            let max = rows.first().and_then(|r| r.first()).cloned().flatten();
            resolve_sequence(c, max.as_deref());
        }
    }
    let mut pools = KeyPools::new();
    for (i, fk) in plan.foreign_keys.iter().enumerate() {
        let used = plan
            .columns
            .iter()
            .any(|c| matches!(c.generator, Generator::ForeignKey { key, .. } if key == i));
        if !used {
            continue;
        }
        let rows = query(session, &sample_keys_sql(engine, fk)?).await?;
        pools.insert(
            i,
            rows.into_iter()
                .map(|r| r.into_iter().map(Option::unwrap_or_default).collect())
                .collect(),
        );
    }
    Ok(pools)
}

async fn query(session: &SessionHandle, sql: &str) -> Result<Vec<Vec<Option<String>>>, CoreError> {
    let res = session
        .execute(
            sql,
            ExecOptions {
                max_rows: Some(saveslot_core::test_data::SAMPLE_KEYS),
                statement_timeout: None,
            },
        )
        .await?;
    match res.outcome {
        StatementOutcome::Rows(rs) => Ok(rs
            .rows
            .iter()
            .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
            .collect()),
        StatementOutcome::Error(e) => Err(CoreError::Invalid(format!(
            "{} (SQLSTATE {})",
            e.message, e.sqlstate
        ))),
        StatementOutcome::Command { .. } => Ok(Vec::new()),
    }
}

/// The first `n` rows the plan will generate with `seed`, as text, with the column names. With
/// `parents_generated`, a foreign key whose table is still empty shows `…1`, `…2`, … instead of
/// failing: its rows are generated first.
pub async fn preview(
    session: &SessionHandle,
    mut plan: TablePlan,
    seed: u64,
    n: usize,
    parents_generated: bool,
) -> Result<(Vec<String>, Vec<Vec<Cell>>), CoreError> {
    let mut pools = prepare(session, &mut plan).await?;
    if parents_generated {
        for (i, fk) in plan.foreign_keys.iter().enumerate() {
            let pool = pools.entry(i).or_default();
            if pool.is_empty() {
                // Distinct, so a key made of foreign keys does not run out.
                pool.extend((1..=n).map(|k| vec![format!("…{k}"); fk.columns.len()]));
            }
        }
    }
    let mut g =
        RowGenerator::new(plan, seed, pools).map_err(|e| CoreError::Invalid(e.to_string()))?;
    let names = g.columns().iter().map(|c| c.name.clone()).collect();
    let rows = (0..n)
        .map(|_| g.next_row())
        .collect::<Result<_, _>>()
        .map_err(|e| CoreError::Invalid(e.to_string()))?;
    Ok((names, rows))
}

/// `main` and, before it, every table it references directly or through other tables, each with
/// the suggested plan and `parent_rows` rows, in foreign-key order. Self references are left to
/// the table's existing rows. `Err` names the tables of a reference cycle.
pub async fn with_referenced_tables(
    session: &SessionHandle,
    database: &str,
    main: GenerateJob,
    parent_rows: u64,
) -> Result<Vec<GenerateJob>, CoreError> {
    let engine = session.info().engine;
    let main_name = (main.plan.schema.clone(), main.plan.table.clone());
    let mut names = vec![main_name.clone()];
    let mut plans: Vec<Option<TablePlan>> = vec![None];
    let mut refs = Vec::new();
    let mut next = 0;
    let mut fks = main.plan.foreign_keys.clone();
    loop {
        let from = names.get(next).cloned().unwrap_or_default();
        for f in &fks {
            let to = (f.ref_schema.clone(), f.ref_table.clone());
            refs.push((from.clone(), to.clone()));
            if !names.contains(&to) {
                let desc = session.describe_table(database, &to.0, &to.1).await?;
                names.push(to);
                plans.push(Some(plan_table(engine, &desc)));
            }
        }
        next += 1;
        match plans.get(next) {
            Some(Some(p)) => fks = p.foreign_keys.clone(),
            _ => break,
        }
    }
    let order = fk_order(&names, &refs).map_err(|cycle| {
        CoreError::Invalid(format!(
            "these tables reference each other in a cycle, so none can be filled first: {}",
            cycle.join(", ")
        ))
    })?;
    let mut main = Some(main);
    Ok(order
        .into_iter()
        .enumerate()
        .filter_map(|(n, i)| match plans.get_mut(i).and_then(Option::take) {
            Some(plan) => Some(GenerateJob {
                plan,
                rows: parent_rows,
                seed: main.as_ref().map_or(0, |m| m.seed) ^ (n as u64 + 1),
            }),
            None => main.take(),
        })
        .collect())
}

/// Generate every job in order; the rows loaded per table (`schema.table`). On a failure or a
/// cancel the table being loaded is rolled back; tables before it stay committed.
pub async fn generate(
    session: &SessionHandle,
    jobs: Vec<GenerateJob>,
    control: &Control,
) -> Result<Vec<(String, u64)>, TransferError> {
    session
        .check_runs_statements()
        .map_err(TransferError::Source)?;
    if session.info().read_only {
        return Err(TransferError::Source(CoreError::Invalid(
            "this connection is read-only, so no test data can be generated".into(),
        )));
    }
    let mut done = Vec::with_capacity(jobs.len());
    for mut job in jobs {
        if control.cancelled() {
            return Err(TransferError::Cancelled);
        }
        let name = format!("{}.{}", job.plan.schema, job.plan.table);
        let fail = |e: String| TransferError::Source(CoreError::Invalid(format!("{name}: {e}")));
        let pools = prepare(session, &mut job.plan)
            .await
            .map_err(|e| fail(e.to_string()))?;
        let rows = RowGenerator::new(job.plan.clone(), job.seed, pools)
            .map_err(|e| fail(e.to_string()))?;
        let columns: Vec<LoadColumn> = rows
            .columns()
            .iter()
            .map(|c| LoadColumn {
                name: c.name.clone(),
                type_name: c.type_name.clone(),
            })
            .collect();
        let width = columns.len();
        let loader = session
            .load(LoadSpec {
                target: LoadTarget {
                    schema: Some(job.plan.schema.clone()),
                    table: job.plan.table.clone(),
                    columns,
                },
                creates: None,
                setup_sql: Vec::new(),
                finish_sql: Vec::new(),
                truncate: false,
                disable_triggers: false,
                commit_every: None,
            })
            .await
            .map_err(|e| fail(e.to_string()))?;
        let mut source = Source {
            rows,
            left: job.rows,
            started: false,
        };
        let summary = copy_stream(&mut source, loader, width, ErrorPolicy::Stop, control)
            .await
            .map_err(|e| match e {
                TransferError::Cancelled => TransferError::Cancelled,
                other => fail(other.to_string()),
            })?;
        done.push((name, summary.loaded));
    }
    Ok(done)
}

/// Generated rows as a stream: the column list, then batches until `left` is used up.
struct Source {
    rows: RowGenerator,
    left: u64,
    started: bool,
}

impl RowSource for Source {
    fn next(&mut self) -> impl Future<Output = StreamEvent> + Send {
        let event = if !self.started {
            self.started = true;
            StreamEvent::Columns(
                self.rows
                    .columns()
                    .iter()
                    .map(|c| ColumnMeta {
                        name: c.name.clone(),
                        type_oid: 0,
                        type_name: Some(c.type_name.clone()),
                        origin: None,
                    })
                    .collect(),
            )
        } else if self.left == 0 {
            StreamEvent::Done
        } else {
            let n = self.left.min(BATCH_ROWS as u64);
            match (0..n)
                .map(|_| self.rows.next_row())
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(batch) => {
                    self.left -= n;
                    StreamEvent::Rows(batch)
                }
                Err(e) => StreamEvent::Failed(CoreError::Invalid(e.to_string())),
            }
        };
        std::future::ready(event)
    }
}
