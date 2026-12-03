//! Per-platform key bindings. Key contexts: `Workspace`, `ConnectionManager`.

use gpui_kit::{App, KeyBinding};

use crate::actions::*;

pub const CTX_WORKSPACE: &str = "Workspace";
pub const CTX_CONNECTION_MANAGER: &str = "ConnectionManager";

/// Platform modifier: `cmd` on macOS, `ctrl` elsewhere.
#[cfg(target_os = "macos")]
macro_rules! m {
    ($k:literal) => {
        concat!("cmd-", $k)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! m {
    ($k:literal) => {
        concat!("ctrl-", $k)
    };
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(m!("q"), Quit, None),
        KeyBinding::new(m!("alt-t"), ToggleTheme, None),
        KeyBinding::new(m!("n"), NewConnection, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new(m!("shift-n"), ShowTestNotification, None),
        KeyBinding::new("escape", BackToConnections, Some(CTX_WORKSPACE)),
    ]);
}
