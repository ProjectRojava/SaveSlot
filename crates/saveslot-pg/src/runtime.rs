use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};

use crate::timing::TimingSink;

/// The tokio runtime that owns all database I/O.
pub struct DriverRuntime {
    rt: Mutex<Option<Runtime>>,
    handle: Handle,
    /// Where sessions opened from now on report their operations (ADR-079).
    timing: Mutex<Option<TimingSink>>,
}

impl DriverRuntime {
    /// Multi-thread runtime with `worker_threads` workers named `saveslot-db-*`.
    pub fn new(worker_threads: usize) -> std::io::Result<Self> {
        let rt = Builder::new_multi_thread()
            .worker_threads(worker_threads.max(1))
            .thread_name("saveslot-db")
            .enable_all()
            .build()?;
        let handle = rt.handle().clone();
        Ok(Self {
            rt: Mutex::new(Some(rt)),
            handle,
            timing: Mutex::new(None),
        })
    }

    /// Default configuration: 2 worker threads.
    pub fn with_defaults() -> std::io::Result<Self> {
        Self::new(2)
    }

    /// Report every operation of sessions opened after this call to `sink` (ADR-079).
    pub fn set_timing_sink(&self, sink: TimingSink) {
        *self.timing.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    }

    pub(crate) fn timing_sink(&self) -> Option<TimingSink> {
        self.timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(fut)
    }

    /// Stop the runtime, waiting up to `timeout` for tasks to finish. Idempotent.
    pub fn shutdown(&self, timeout: Duration) {
        let rt = self.rt.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(rt) = rt {
            // The last reference can be dropped by a task running on this very runtime (a detached
            // future holding an `Arc<DriverRuntime>` that finishes on a worker thread). Blocking
            // shutdown would panic there, so stop without waiting in that case.
            if Handle::try_current().is_ok() {
                rt.shutdown_background();
            } else {
                rt.shutdown_timeout(timeout);
            }
        }
    }
}

impl Drop for DriverRuntime {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn dropping_the_runtime_from_one_of_its_own_tasks_does_not_panic() {
        let rt = Arc::new(DriverRuntime::new(1).unwrap());
        let inner = rt.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        rt.spawn(async move {
            // The last strong reference is released on a worker thread.
            drop(inner);
            let _ = tx.send(());
        });
        drop(rt);
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
