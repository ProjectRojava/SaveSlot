//! Per-platform key bindings. Key contexts: `Workspace`, `ConnectionManager`.

use gpui_kit::{App, KeyBinding};

use crate::actions::*;

pub const CTX_WORKSPACE: &str = "Workspace";
pub const CTX_SIDEBAR: &str = "Sidebar";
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
        KeyBinding::new("enter", Connect, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new(m!("e"), EditConnection, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new(m!("d"), DuplicateConnection, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new("delete", DeleteConnection, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new("escape", CancelConnect, Some(CTX_CONNECTION_MANAGER)),
        KeyBinding::new(m!("shift-w"), Disconnect, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("r"), Reconnect, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("f"), FocusSidebarFilter, Some(CTX_WORKSPACE)),
        KeyBinding::new("f5", Refresh, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("w"), CloseTab, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("shift-pageup"), MoveTabLeft, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("shift-pagedown"), MoveTabRight, Some(CTX_WORKSPACE)),
        KeyBinding::new("up", SidebarUp, Some(CTX_SIDEBAR)),
        KeyBinding::new("down", SidebarDown, Some(CTX_SIDEBAR)),
        KeyBinding::new("left", SidebarLeft, Some(CTX_SIDEBAR)),
        KeyBinding::new("right", SidebarRight, Some(CTX_SIDEBAR)),
        KeyBinding::new("enter", SidebarActivate, Some(CTX_SIDEBAR)),
    ]);
}
