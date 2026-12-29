//! App-wide state stored as a GPUI global (design §6.1).

use std::sync::Arc;

use gpui_kit::Global;
use saveslot_core::{ConnectionProfile, Secret};
use saveslot_pg::DriverRuntime;
use saveslot_store::{
    AppStateFile, HistoryStore, MemorySecretStore, SecretStore, Store, WindowState,
};
use uuid::Uuid;

/// Remembered state (window, widths) and the user's preferences.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub state: AppStateFile,
    /// `settings.toml`.
    pub user: saveslot_store::UserSettings,
}

pub struct AppState {
    pub store: Store,
    pub settings: Settings,
    pub runtime: Arc<DriverRuntime>,
    /// Persistent secrets (OS keychain, or memory when none exists).
    pub secrets: Arc<dyn SecretStore>,
    /// False when the keychain probe failed: the UI warns "passwords will not be saved".
    pub keychain_persistent: bool,
    /// Passwords entered at the prompt, remembered until quit.
    pub session_secrets: Arc<MemorySecretStore>,
    /// The local SQLite store (`saveslot.db`).
    pub db: Arc<saveslot_store::LocalDb>,
    /// Query history (in `saveslot.db`).
    pub history: Arc<HistoryStore>,
    /// The folder opened as a workspace (ADR-085).
    pub workspace: Option<gpui_kit::Entity<crate::workspace_state::WorkspaceState>>,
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

    /// Remember which server a profile reached (`CockroachDB v26.4.0`), for the connection list.
    pub fn remember_server(&mut self, id: Uuid, label: String) {
        self.settings
            .state
            .last_server
            .insert(id.to_string(), label);
    }

    pub fn last_server(&self, id: Uuid) -> Option<&str> {
        self.settings
            .state
            .last_server
            .get(&id.to_string())
            .map(String::as_str)
    }

    /// Persist `state.json`; failures are logged, never fatal.
    pub fn flush(&self) {
        if let Err(e) = self.store.save_state(&self.settings.state) {
            tracing::warn!(error = %e, "could not save state.json");
        }
    }

    /// What quitting does, which closes no connection: save the state, stop the driver runtime
    /// within 2 s (design §6.2), then move the local database's log into its file.
    pub fn shut_down(&self) {
        self.flush();
        self.runtime.shutdown(std::time::Duration::from_secs(2));
        self.db.checkpoint();
    }

    /// Keychain entry for a profile's proxy password (derived from the profile id, so the proxy and
    /// the database passwords never overwrite each other).
    pub fn proxy_secret_id(profile_id: Uuid) -> Uuid {
        Uuid::new_v5(&profile_id, b"saveslot proxy password")
    }

    /// Fill in the saved proxy password on a copy of a profile used to connect. A password typed in
    /// the form (already on the profile) wins.
    pub fn with_proxy_secret(&self, p: &mut ConnectionProfile) {
        if !p.is_networked() || p.transport.is_default() || p.proxy_password.is_some() {
            return;
        }
        let id = Self::proxy_secret_id(p.id);
        p.proxy_password = self
            .session_secrets
            .get(id)
            .ok()
            .flatten()
            .or_else(|| self.secrets.get(id).ok().flatten());
    }

    /// Keep a proxy password typed in the form: in the keychain, or for this run when there is none.
    pub fn store_proxy_secret(&self, profile_id: Uuid, secret: &Secret) {
        use saveslot_store::SecretStore as _;
        let id = Self::proxy_secret_id(profile_id);
        if self.secrets.set(id, secret).is_ok() {
            let _ = self.session_secrets.delete(id);
        } else {
            let _ = self.session_secrets.set(id, secret);
        }
    }

    pub fn forget_proxy_secret(&self, profile_id: Uuid) {
        use saveslot_store::SecretStore as _;
        let id = Self::proxy_secret_id(profile_id);
        let _ = self.secrets.delete(id);
        let _ = self.session_secrets.delete(id);
    }

    /// The password remembered for this run only (not the keychain).
    pub fn session_secret(&self, id: Uuid) -> Option<Secret> {
        self.session_secrets.get(id).ok().flatten()
    }

    /// The remembered password for a profile: this session's first, then the keychain.
    /// Nothing for a data source without a server: it has no password, whatever its file says.
    pub fn secret_for(&self, p: &ConnectionProfile) -> Option<Secret> {
        if !p.is_networked() {
            return None;
        }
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
