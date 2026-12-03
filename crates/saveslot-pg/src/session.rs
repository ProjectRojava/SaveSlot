//! Session actor + handle (design §6.3). The handle's futures await only `tokio::sync`
//! primitives, which are executor-agnostic, so GPUI can poll them on its own executor.

use std::sync::Arc;
use std::time::Duration;

use saveslot_core::{Cell, ColumnMeta, CoreError, DbError, ResultSet};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_postgres::{CancelToken, NoTls, SimpleQueryMessage};

use crate::DriverRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    Busy,
    Broken,
}

enum Command {
    Query {
        sql: String,
        max_rows: usize,
        reply: oneshot::Sender<Result<Arc<ResultSet>, CoreError>>,
    },
    /// Fake-session only: sleep then reply with one row (used by the UI demo and tests).
    Sleep {
        dur: Duration,
        reply: oneshot::Sender<Result<Arc<ResultSet>, CoreError>>,
    },
    Close,
}

/// Cheap, cloneable handle to a session actor running on the [`DriverRuntime`].
#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::Sender<Command>,
    cancel: Option<CancelToken>,
    state: watch::Receiver<SessionState>,
}

impl SessionHandle {
    /// Connect with a libpq-style connection string (no TLS yet; see spike S5 / Phase 1).
    pub async fn connect(rt: &DriverRuntime, conn_str: &str) -> Result<Self, CoreError> {
        let conn_str = conn_str.to_owned();
        // The connect itself must run on the driver runtime (it needs the tokio reactor);
        // the caller only awaits a oneshot.
        let (tx_res, rx_res) = oneshot::channel();
        rt.spawn(async move {
            let _ = tx_res.send(Self::connect_inner(&conn_str).await);
        });
        rx_res.await.map_err(|_| CoreError::SessionClosed)?
    }

    async fn connect_inner(conn_str: &str) -> Result<Self, CoreError> {
        let (client, connection) = tokio_postgres::connect(conn_str, NoTls)
            .await
            .map_err(|e| to_core(&e))?;
        let cancel = client.cancel_token();
        let (state_tx, state_rx) = watch::channel(SessionState::Idle);
        let state_tx = Arc::new(state_tx);
        let st = state_tx.clone();
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::warn!(error = %e, "connection ended");
            }
            let _ = st.send(SessionState::Broken);
        });
        let (tx, mut rx) = mpsc::channel::<Command>(16);
        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Command::Query {
                        sql,
                        max_rows,
                        reply,
                    } => {
                        let _ = state_tx.send(SessionState::Busy);
                        let res = run_query(&client, &sql, max_rows).await;
                        let _ = state_tx.send(SessionState::Idle);
                        // The requester may have been dropped; that is not an error.
                        let _ = reply.send(res);
                    }
                    Command::Sleep { reply, .. } => {
                        let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
                    }
                    Command::Close => break,
                }
            }
        });
        Ok(Self {
            tx,
            cancel: Some(cancel),
            state: state_rx,
        })
    }

    /// A session with no database behind it: `sleep` waits then answers. For UI demos/tests.
    pub fn fake(rt: &DriverRuntime) -> Self {
        let (tx, mut rx) = mpsc::channel::<Command>(16);
        let (_state_tx, state_rx) = watch::channel(SessionState::Idle);
        rt.spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    Command::Sleep { dur, reply } => {
                        tokio::time::sleep(dur).await;
                        let rs = ResultSet {
                            columns: vec![ColumnMeta {
                                name: "ok".into(),
                                type_oid: 25,
                                type_name: Some("text".into()),
                                origin: None,
                            }],
                            rows: vec![vec![Cell::text("fake")]],
                            ..Default::default()
                        };
                        let _ = reply.send(Ok(Arc::new(rs)));
                    }
                    Command::Query { reply, .. } => {
                        let _ = reply.send(Ok(Arc::new(ResultSet::default())));
                    }
                    Command::Close => break,
                }
            }
        });
        Self {
            tx,
            cancel: None,
            state: state_rx,
        }
    }

    pub fn state(&self) -> SessionState {
        *self.state.borrow()
    }

    /// Run `sql`, returning at most `max_rows` rows (text values).
    pub async fn query(&self, sql: &str, max_rows: usize) -> Result<Arc<ResultSet>, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Query {
                sql: sql.to_owned(),
                max_rows,
                reply,
            })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    pub async fn sleep(&self, dur: Duration) -> Result<Arc<ResultSet>, CoreError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Command::Sleep { dur, reply })
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }

    /// Out-of-band cancel over a separate socket; bypasses the command queue.
    /// The future is driven on `rt`, so it can be called (and awaited) from the UI thread.
    pub async fn cancel(&self, rt: &DriverRuntime) -> Result<(), CoreError> {
        let Some(token) = self.cancel.clone() else {
            return Ok(());
        };
        let (tx, rx) = oneshot::channel();
        rt.spawn(async move {
            let _ = tx.send(token.cancel_query(NoTls).await);
        });
        match rx.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(to_core(&e)),
            Err(_) => Err(CoreError::SessionClosed),
        }
    }

    /// Ask the actor to stop (best effort, never blocks).
    pub fn close(&self) {
        let _ = self.tx.try_send(Command::Close);
    }
}

async fn run_query(
    client: &tokio_postgres::Client,
    sql: &str,
    max_rows: usize,
) -> Result<Arc<ResultSet>, CoreError> {
    let msgs = client.simple_query(sql).await.map_err(|e| to_core(&e))?;
    let mut rs = ResultSet::default();
    for m in msgs {
        match m {
            SimpleQueryMessage::Row(row) => {
                if rs.columns.is_empty() {
                    rs.columns = row
                        .columns()
                        .iter()
                        .map(|c| ColumnMeta {
                            name: c.name().to_owned(),
                            type_oid: 0,
                            type_name: None,
                            origin: None,
                        })
                        .collect();
                }
                if rs.rows.len() >= max_rows {
                    rs.truncated = true;
                    continue;
                }
                rs.rows.push(
                    (0..row.len())
                        .map(|i| row.get(i).map_or(Cell::Null, Cell::text))
                        .collect(),
                );
            }
            SimpleQueryMessage::CommandComplete(n) => rs.command_tag = Some(format!("{n} rows")),
            _ => {}
        }
    }
    Ok(Arc::new(rs))
}

fn to_core(e: &tokio_postgres::Error) -> CoreError {
    if let Some(db) = e.as_db_error() {
        return CoreError::from(DbError {
            sqlstate: db.code().code().to_owned(),
            severity: db.severity().to_owned(),
            message: db.message().to_owned(),
            detail: db.detail().map(str::to_owned),
            hint: db.hint().map(str::to_owned),
            position: match db.position() {
                Some(tokio_postgres::error::ErrorPosition::Original(p)) => Some(*p),
                _ => None,
            },
        });
    }
    CoreError::Connect {
        kind: saveslot_core::ConnectErrorKind::Other,
        message: e.to_string(),
    }
}
