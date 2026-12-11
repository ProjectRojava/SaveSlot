//! SQLite sessions (ADR-018): the same [`SessionHandle`] and commands, served by a
//! [`saveslot_sqlite::Engine`] on a dedicated OS thread. SQLite calls block, so they never run on
//! the driver runtime or the UI thread; the handle's futures still await only `tokio::sync`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use saveslot_core::{ApplyError, ConnectionProfile, CoreError, StreamEvent};
use saveslot_sqlite::Engine;
use tokio::sync::{mpsc, oneshot, watch};

use super::{Canceller, Command, SessionHandle, SessionState};

/// Work for the engine's thread (introspection and other engine-specific calls).
pub(crate) type SqliteJob = Box<dyn FnOnce(&mut Engine) + Send>;

impl SessionHandle {
    /// Open the profile's file on a new thread. The future resolves once the file is open.
    pub(super) async fn connect_sqlite(profile: &ConnectionProfile) -> Result<Self, CoreError> {
        profile.validate()?;
        let profile = profile.clone();
        let (opened_tx, opened_rx) = oneshot::channel();
        let (tx, rx) = mpsc::channel::<Command>(16);
        let (state_tx, state_rx) = watch::channel(SessionState::Idle);
        let tx_status = Arc::new(AtomicU8::new(0));
        let thread_tx_status = tx_status.clone();
        std::thread::Builder::new()
            .name("saveslot-sqlite".into())
            .spawn(move || {
                let engine = match Engine::open(&profile) {
                    Ok(e) => e,
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                        return;
                    }
                };
                let info = Arc::new(engine.info().clone());
                let interrupt = Arc::new(engine.interrupt_handle());
                if opened_tx.send(Ok((info, interrupt))).is_err() {
                    // The caller gave up on connecting; close the file.
                    return;
                }
                serve(engine, rx, &state_tx, &thread_tx_status);
            })
            .map_err(|e| CoreError::Invalid(format!("could not start the SQLite thread: {e}")))?;
        let (info, interrupt) = opened_rx.await.map_err(|_| CoreError::SessionClosed)??;
        Ok(Self {
            tx,
            cancel: Canceller::Sqlite(interrupt),
            state: state_rx,
            info,
            tx_status,
        })
    }

    /// Run `f` on the engine of a SQLite session. Other sessions refuse the job (their actor drops
    /// it), which surfaces as `SessionClosed`; callers branch on the engine first.
    pub(crate) async fn on_sqlite<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Engine) -> Result<T, CoreError> + Send + 'static,
    ) -> Result<T, CoreError> {
        let (reply, rx) = oneshot::channel();
        let job: SqliteJob = Box::new(move |engine| {
            let _ = reply.send(f(engine));
        });
        self.tx
            .send(Command::Sqlite(job))
            .await
            .map_err(|_| CoreError::SessionClosed)?;
        rx.await.map_err(|_| CoreError::SessionClosed)?
    }
}

/// The engine thread's loop: one command at a time, until every handle is gone or `Close`.
fn serve(
    mut engine: Engine,
    mut rx: mpsc::Receiver<Command>,
    state: &watch::Sender<SessionState>,
    tx_status: &AtomicU8,
) {
    while let Some(cmd) = rx.blocking_recv() {
        if matches!(cmd, Command::Close) {
            break;
        }
        let _ = state.send(SessionState::Busy);
        match cmd {
            Command::Ping { reply } => {
                let _ = reply.send(engine.ping());
            }
            Command::Query {
                sql,
                max_rows,
                timeout,
                reply,
            } => {
                let res = engine.query_timeout(&sql, max_rows, timeout).map(Arc::new);
                let _ = reply.send(res);
            }
            Command::Params { sql, params, reply } => {
                let _ = reply.send(engine.query_params(&sql, &params).map(Arc::new));
            }
            Command::Exec {
                sql,
                binds,
                opts,
                reply,
            } => {
                let res = engine.execute_bound(&sql, &binds.values, opts);
                tx_status.store(res.tx.to_u8(), Ordering::SeqCst);
                let _ = reply.send(res);
            }
            Command::Apply { plan, opts, reply } => {
                let res = if plan.engine == saveslot_core::EngineKind::Sqlite {
                    engine.apply(&plan, opts)
                } else {
                    Err(ApplyError::Session(
                        "the plan was made for another engine".into(),
                    ))
                };
                let _ = reply.send(res);
            }
            Command::Stream {
                sql,
                params,
                batch_rows,
                out,
                ..
            } => {
                // Cancel interrupts the statement (`Canceller::Sqlite`); a dropped receiver stops
                // it through `emit`.
                engine.stream(&sql, &params, batch_rows, &mut |ev: StreamEvent| {
                    out.blocking_send(ev).is_ok()
                });
            }
            Command::Sleep { reply, .. } => {
                let _ = reply.send(Err(CoreError::Invalid("not a fake session".into())));
            }
            Command::Load { spec, rx, ready } => {
                crate::load::serve_sqlite_load(&mut engine, spec, rx, ready)
            }
            Command::Sqlite(job) => job(&mut engine),
            Command::Close => {}
        }
        let _ = state.send(SessionState::Idle);
    }
    // `engine` drops here and closes the file.
}
