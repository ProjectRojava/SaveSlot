//! App-wide state stored as a GPUI global (design §6.1).

use std::sync::Arc;

use gpui_kit::Global;
use saveslot_core::{ConnectionProfile, Secret};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_store::{
    AppStateFile, HistoryStore, MemorySecretStore, SecretStore, Store, WindowState,
};
use uuid::Uuid;

/// Settings placeholder; real settings arrive in later phases.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub state: AppStateFile,
}

/// Maximum metadata sessions per profile (design §6.4).
pub const DEFAULT_MAX_SESSIONS: usize = 8;

pub struct AppState {
    pub store: Store,
    pub settings: Settings,
    pub runtime: Arc<DriverRuntime>,
    /// A database-less session used by the Phase 0 async demo.
    pub demo_session: SessionHandle,
    /// Persistent secrets (OS keychain, or memory when none exists).
    pub secrets: Arc<dyn SecretStore>,
    /// False when the keychain probe failed: the UI warns "passwords will not be saved".
    pub keychain_persistent: bool,
    /// Passwords entered at the prompt, remembered until quit.
    pub session_secrets: Arc<MemorySecretStore>,
    /// Query history (`history.jsonl`).
    pub history: Arc<HistoryStore>,
}

impl Global for AppState {}

impl AppState {
    pub fn remember_window(&mut self, w: WindowState) {
        self.settings.state.window = Some(w);
    }

    pub fn sidebar_width(&self) -> f32 {
        self.settings
            .state
            .sidebar_width
            .unwrap_or(280.0)
            .clamp(160.0, 700.0)
    }

    pub fn remember_dark(&mut self, dark: bool) {
        self.settings.state.dark_mode = Some(dark);
    }

    pub fn touch_last_used(&mut self, id: Uuid) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.settings.state.last_used.insert(id.to_string(), now);
    }

    pub fn last_used(&self, id: Uuid) -> u64 {
        self.settings
            .state
            .last_used
            .get(&id.to_string())
            .copied()
            .unwrap_or(0)
    }

    /// Persist `state.json`; failures are logged, never fatal.
    pub fn flush(&self) {
        if let Err(e) = self.store.save_state(&self.settings.state) {
            tracing::warn!(error = %e, "could not save state.json");
        }
    }

    /// The remembered password for a profile: this session's first, then the keychain.
    pub fn secret_for(&self, p: &ConnectionProfile) -> Option<Secret> {
        if let Ok(Some(s)) = self.session_secrets.get(p.id) {
            return Some(s);
        }
        match self.secrets.get(p.id) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the keychain");
                None
            }
        }
    }

    /// Store a password: in the keychain when `persist`, else for this session only.
    pub fn store_secret(&self, id: Uuid, secret: &Secret, persist: bool) {
        use saveslot_store::SecretStore as _;
        if persist {
            if let Err(e) = self.secrets.set(id, secret) {
                tracing::warn!(error = %e, "could not save the password; keeping it for this session");
                let _ = self.session_secrets.set(id, secret);
            }
            let _ = self.session_secrets.delete(id);
        } else {
            let _ = self.session_secrets.set(id, secret);
            let _ = self.secrets.delete(id);
        }
    }

    pub fn forget_secret(&self, id: Uuid) {
        let _ = self.secrets.delete(id);
        let _ = self.session_secrets.delete(id);
    }
}
