use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use tokio::runtime::{Builder, Handle, Runtime};

/// The tokio runtime that owns all database I/O.
pub struct DriverRuntime {
    rt: Mutex<Option<Runtime>>,
    handle: Handle,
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
        })
    }

    /// Default configuration: 2 worker threads.
    pub fn with_defaults() -> std::io::Result<Self> {
        Self::new(2)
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
            rt.shutdown_timeout(timeout);
        }
    }
}

impl Drop for DriverRuntime {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}
