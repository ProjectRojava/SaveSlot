//! MySQL and MariaDB sessions (ADR-082): the same [`SessionHandle`] and commands as every other
//! engine, served by an async actor on the driver runtime that owns a [`saveslot_mysql::Connection`].
//!
//! Cancel is `KILL QUERY` on a side connection ([`Canceller::MySql`]), so it never waits behind the
//! statement it wants to stop. The actor never drops a driver future that is mid-read: a timeout or
//! a cancel kills the statement on the server and the same future then ends with the server's
//! error, which keeps the connection usable for the next command.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use saveslot_core::sql::command_tag;
use saveslot_core::{
    ApplyError, Cell, ColumnMeta, ColumnOrigin, ConnectionProfile, CoreError, DbError, EngineKind,
    ExecResult, ResultSet, SchemaError, Secret, StatementOutcome, StreamEvent, TxStatus,
    transaction_after,
};
use saveslot_mysql::{Column, Connection, KillHandle, MySqlError, Outcome};
use tokio::sync::{mpsc, oneshot, watch};

use super::{AbortOnDrop, Canceller, Command, Envelope, SessionHandle, SessionState};
use crate::DriverRuntime;
use saveslot_core::timing::OpKind;

impl SessionHandle {
    /// Connect to a MySQL or MariaDB server on the driver runtime (the driver needs its reactor)
    /// and start the actor. The caller only awaits a oneshot, so dropping the future aborts the
    /// attempt.
    pub(super) async fn connect_mysql(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        profile.validate()?;
        let profile = profile.clone();
        let (tx_res, rx_res) = oneshot::channel();
        let join = rt.spawn(async move {
            let _ = tx_res.send(Self::connect_mysql_inner(profile, password).await);
        });
        let _guard = AbortOnDrop(join);
        rx_res.await.map_err(|_| CoreError::Cancelled)?
    }

    async fn connect_mysql_inner(
        profile: ConnectionProfile,
        password: Option<Secret>,
    ) -> Result<Self, CoreError> {
        let conn = Connection::connect(&profile, password)
            .await
            .map_err(CoreError::from)?;
        let info = Arc::new(conn.info().clone());
        let (state_tx, state_rx) = watch::channel(SessionState::Idle);
        let (tx, rx) = mpsc::channel::<Envelope>(16);
        let tx_status = Arc::new(AtomicU8::new(0));
        let keepalive = (profile.session.keepalive_secs > 0)
            .then(|| Duration::from_secs(profile.session.keepalive_secs));
        let cancel = Canceller::MySql(Arc::new(conn.kill_handle()), state_rx.clone());
        tokio::spawn(serve(conn, rx, state_tx, tx_status.clone(), keepalive));
        Ok(Self {
            tx,
            cancel,
            state: state_rx,
            info,
            tx_status,
            timing: Default::default(),
        })
    }
}

impl Canceller {
    /// Kill the running statement. Nothing is sent to an idle session: there is nothing to stop,
    /// and a kill that lands after the next statement began would stop that one instead.
    pub(super) async fn fire_mysql(
        kill: &KillHandle,
        state: &watch::Receiver<SessionState>,
    ) -> Result<(), CoreError> {
        if *state.borrow() != SessionState::Busy {
            return Ok(());
        }
        kill.kill().await.map_err(CoreError::from)
    }
}

/// Work on the actor's connection: introspection and other calls that need the driver itself.
/// The future borrows the connection, so the actor runs it to the end before the next command.
pub(crate) type MySqlJob = Box<
    dyn for<'c> FnOnce(&'c mut Connection) -> Pin<Box<dyn Future<Output = ()> + Send + 'c>> + Send,
>;

impl SessionHandle {
    /// Run `f` on the connection of a MySQL or MariaDB session. Other sessions refuse the job
    /// (their actor drops it), which surfaces as `SessionClosed`; callers branch on the engine
    /// first.
    pub(crate) async fn on_mysql<T, F>(&self, f: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: for<'c> FnOnce(
                &'c mut Connection,
            )
                -> Pin<Box<dyn Future<Output = Result<T, CoreError>> + Send + 'c>>
            + Send
            + 'static,
    {
        self.timed(
            OpKind::EngineCall,
            None,
            Result::is_ok,
            move |mark| async move {
                let (reply, rx) = oneshot::channel();
                let job: MySqlJob = Box::new(move |conn| {
                    Box::pin(async move {
                        let _ = reply.send(f(conn).await);
                    })
                });
                self.send(Command::MySql(job), mark)
                    .await
                    .map_err(|_| CoreError::SessionClosed)?;
                rx.await.map_err(|_| CoreError::SessionClosed)?
            },
        )
        .await
    }

    pub(crate) fn is_mysql_family(&self) -> bool {
        matches!(self.info().engine, EngineKind::MySql | EngineKind::MariaDb)
    }
}

const NOT_YET: &str = "is not available for MySQL and MariaDB yet";

/// The actor: one command at a time until every handle is gone or `Close`.
async fn serve(
    mut conn: Connection,
    mut rx: mpsc::Receiver<Envelope>,
    state: watch::Sender<SessionState>,
    tx_status: Arc<AtomicU8>,
    keepalive: Option<Duration>,
) {
    let kill = conn.kill_handle();
    let mut in_tx = false;
    loop {
        // While idle, optionally ping so NATs, proxies and the server's own idle limits see
        // traffic. A session inside a transaction is left alone.
        let next = match keepalive {
            Some(every) => tokio::select! {
                c = rx.recv() => c,
                () = tokio::time::sleep(every) => {
                    if !in_tx {
                        let _ = conn.ping().await;
                    }
                    continue;
                }
            },
            None => rx.recv().await,
        };
        let Some(envelope) = next else { break };
        let cmd = envelope.open();
        if matches!(cmd, Command::Close) {
            break;
        }
        let _ = state.send(SessionState::Busy);
        let mut lost = false;
        match cmd {
            Command::Ping { reply } => {
                let res = conn.ping().await.map_err(CoreError::from);
                lost = matches!(res, Err(CoreError::SessionClosed));
                let _ = reply.send(res);
            }
            Command::Query {
                sql,
                max_rows,
                timeout,
                reply,
            } => {
                let (res, _) =
                    with_timeout(&kill, timeout, conn.run(&sql, &[], Some(max_rows))).await;
                lost = matches!(res, Err(MySqlError::Lost(_)));
                if res.is_ok() {
                    in_tx = transaction_after(in_tx, &sql);
                }
                let _ = reply.send(
                    res.map(|o| Arc::new(result_set(&sql, o)))
                        .map_err(|e| e.into_core_for(&sql)),
                );
            }
            Command::Params { sql, params, reply } => {
                let values: Vec<Option<String>> = params.into_iter().map(Some).collect();
                let res = conn.run(&sql, &values, None).await;
                lost = matches!(res, Err(MySqlError::Lost(_)));
                let _ = reply.send(
                    res.map(|o| Arc::new(result_set(&sql, o)))
                        .map_err(|e| e.into_core_for(&sql)),
                );
            }
            Command::Exec {
                sql,
                binds,
                opts,
                reply,
            } => {
                let started = Instant::now();
                let (res, timed_out) = with_timeout(
                    &kill,
                    opts.statement_timeout,
                    conn.run(&sql, &binds.values, opts.max_rows),
                )
                .await;
                lost = matches!(res, Err(MySqlError::Lost(_)));
                let outcome = match res {
                    Ok(o) => {
                        in_tx = transaction_after(in_tx, &sql);
                        statement_outcome(&sql, o)
                    }
                    Err(e) => StatementOutcome::Error(db_error(e, &sql, timed_out)),
                };
                let tx = if in_tx {
                    TxStatus::InTransaction
                } else {
                    TxStatus::Idle
                };
                tx_status.store(tx.to_u8(), Ordering::SeqCst);
                let _ = reply.send(ExecResult {
                    outcome,
                    elapsed: started.elapsed(),
                    notices: Vec::new(),
                    tx,
                });
            }
            Command::Stream {
                sql,
                params,
                batch_rows,
                out,
                ..
            } => {
                lost = run_stream(&mut conn, &kill, &sql, &params, batch_rows, &out).await;
            }
            Command::Apply { plan, opts, reply } => {
                let res = if in_tx {
                    // `START TRANSACTION` commits what is open: that is the user's to decide.
                    Err(ApplyError::Session(
                        "this session has a transaction open; commit or roll it back first, \
                         then apply the changes"
                            .into(),
                    ))
                } else if plan.engine != conn.info().engine {
                    Err(ApplyError::Session(
                        "the plan was made for another engine".into(),
                    ))
                } else {
                    saveslot_mysql::apply_plan(&mut conn, &plan, opts).await
                };
                if matches!(res, Err(ApplyError::Ambiguous(_) | ApplyError::Session(_))) {
                    lost = conn.ping().await.is_err();
                }
                let _ = reply.send(res);
            }
            Command::RunSchema {
                statements,
                atomic,
                reply,
            } => {
                let res = saveslot_mysql::run_schema(&mut conn, &statements, atomic).await;
                if matches!(
                    res,
                    Err(SchemaError::Ambiguous { .. } | SchemaError::Session(_))
                ) {
                    lost = conn.ping().await.is_err();
                }
                let _ = reply.send(res);
            }
            Command::Load { ready, .. } => {
                let _ = ready.send(Err(CoreError::Invalid(format!(
                    "loading rows {NOT_YET} (phase 16i)"
                ))));
            }
            Command::Sleep { reply, .. } => {
                let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
            }
            Command::MySql(job) => job(&mut conn).await,
            // Dropping the job drops its reply: the caller sees `SessionClosed`.
            Command::Sqlite(_) => {}
            Command::Close => {}
        }
        if lost {
            // The connection is gone; every later command would fail the same way.
            let _ = state.send(SessionState::Broken);
            return;
        }
        let _ = state.send(SessionState::Idle);
    }
}

/// Await `work`, and when `timeout` passes first, kill the statement and keep awaiting the same
/// future: it ends with the server's "interrupted" error, which leaves the connection in step.
/// The flag says the timeout fired.
async fn with_timeout<T>(
    kill: &KillHandle,
    timeout: Option<Duration>,
    work: impl Future<Output = T>,
) -> (T, bool) {
    let mut work = std::pin::pin!(work);
    let Some(limit) = timeout else {
        return (work.await, false);
    };
    let timer = tokio::time::sleep(limit);
    tokio::pin!(timer);
    let mut fired = false;
    loop {
        tokio::select! {
            out = &mut work => return (out, fired),
            () = &mut timer, if !fired => {
                fired = true;
                let _ = kill.kill().await;
            }
        }
    }
}

/// Stream one statement to `out`. True when the connection was lost.
async fn run_stream(
    conn: &mut Connection,
    kill: &KillHandle,
    sql: &str,
    params: &[String],
    batch_rows: usize,
    out: &mpsc::Sender<StreamEvent>,
) -> bool {
    use futures_util::StreamExt;

    let values: Vec<Option<String>> = params.iter().cloned().map(Some).collect();
    let mut batches = match conn.stream(sql, &values, batch_rows).await {
        Ok(b) => b,
        Err(e) => {
            let lost = matches!(e, MySqlError::Lost(_));
            let _ = out.send(StreamEvent::Failed(e.into_core_for(sql))).await;
            return lost;
        }
    };
    let mut stopped = false;
    let mut lost = false;
    loop {
        let next = tokio::select! {
            b = batches.next() => b,
            // The consumer dropped the receiver: stop the statement on the server.
            () = out.closed() => {
                let _ = kill.kill().await;
                stopped = true;
                break;
            }
        };
        match next {
            Some(Ok(batch)) => {
                if let Some(columns) = batch.columns
                    && out
                        .send(StreamEvent::Columns(column_meta(&columns)))
                        .await
                        .is_err()
                {
                    stopped = true;
                    let _ = kill.kill().await;
                    break;
                }
                if !batch.rows.is_empty() {
                    let rows = batch.rows.into_iter().map(cells).collect();
                    // Awaiting a full channel is the back-pressure.
                    if out.send(StreamEvent::Rows(rows)).await.is_err() {
                        stopped = true;
                        let _ = kill.kill().await;
                        break;
                    }
                }
            }
            Some(Err(e)) => {
                lost = matches!(e, MySqlError::Lost(_));
                let _ = out.send(StreamEvent::Failed(e.into_core_for(sql))).await;
                return lost;
            }
            None => break,
        }
    }
    // A stopped stream is dropped with its rows unread: the driver finishes the result before the
    // next command (the early-drop test proves the session stays usable).
    if !stopped {
        let _ = out.send(StreamEvent::Done).await;
    }
    lost
}

fn cells(row: Vec<Option<String>>) -> Vec<Cell> {
    row.into_iter()
        .map(|v| v.map_or(Cell::Null, Cell::text))
        .collect()
}

fn column_meta(columns: &[Column]) -> Vec<ColumnMeta> {
    columns
        .iter()
        .map(|c| ColumnMeta {
            name: c.name.clone(),
            // MySQL has no type OIDs; the name carries what the wire says.
            type_oid: 0,
            type_name: (!c.type_name.is_empty()).then(|| c.type_name.clone()),
            origin: c
                .origin
                .as_ref()
                .map(|(table, column)| ColumnOrigin::Named {
                    schema: c.schema.clone(),
                    table: table.clone(),
                    column: column.clone(),
                }),
        })
        .collect()
}

fn result_set(sql: &str, outcome: Outcome) -> ResultSet {
    match outcome {
        Outcome::Rows {
            columns,
            rows,
            truncated,
        } => ResultSet {
            command_tag: Some(format!("SELECT {}", rows.len())),
            columns: column_meta(&columns),
            rows: rows.into_iter().map(cells).collect(),
            truncated,
        },
        Outcome::Done { affected_rows, .. } => ResultSet {
            command_tag: Some(command_tag(sql, affected_rows)),
            ..ResultSet::default()
        },
    }
}

fn statement_outcome(sql: &str, outcome: Outcome) -> StatementOutcome {
    match outcome {
        Outcome::Done { affected_rows, .. } => StatementOutcome::Command {
            tag: command_tag(sql, affected_rows),
            rows_affected: affected_rows,
        },
        rows => StatementOutcome::Rows(Arc::new(result_set(sql, rows))),
    }
}

/// An editor statement's error as the outcome the UI shows. A statement stopped by the user or by
/// the timeout is `57014`, which `ExecResult::is_cancelled` recognises.
fn db_error(e: MySqlError, sql: &str, timed_out: bool) -> DbError {
    let stopped = |message: &str| DbError {
        sqlstate: "57014".into(),
        severity: "ERROR".into(),
        message: message.into(),
        detail: None,
        hint: None,
        position: None,
        context: None,
    };
    match e.into_core_for(sql) {
        CoreError::Db(db) => *db,
        CoreError::Cancelled if timed_out => {
            stopped("canceling statement due to statement timeout")
        }
        CoreError::Cancelled => stopped("canceling statement due to user request"),
        other => DbError {
            sqlstate: "08006".into(),
            severity: "ERROR".into(),
            message: other.to_string(),
            detail: None,
            hint: None,
            position: None,
            context: None,
        },
    }
}
