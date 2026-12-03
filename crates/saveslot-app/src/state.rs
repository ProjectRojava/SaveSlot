//! App-wide state stored as a GPUI global (design §6.1).

use std::sync::Arc;

use gpui_kit::Global;
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_store::{AppStateFile, Store, WindowState};

/// Settings placeholder; real settings arrive in Phase 1+.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub state: AppStateFile,
}

pub struct AppState {
    pub store: Store,
    pub settings: Settings,
    pub runtime: Arc<DriverRuntime>,
    /// A database-less session used by the Phase 0 async demo.
    pub demo_session: SessionHandle,
}

impl Global for AppState {}

impl AppState {
    pub fn remember_window(&mut self, w: WindowState) {
        self.settings.state.window = Some(w);
    }

    pub fn remember_dark(&mut self, dark: bool) {
        self.settings.state.dark_mode = Some(dark);
    }

    /// Persist `state.json`; failures are logged, never fatal.
    pub fn flush(&self) {
        if let Err(e) = self.store.save_state(&self.settings.state) {
            tracing::warn!(error = %e, "could not save state.json");
        }
    }
}
