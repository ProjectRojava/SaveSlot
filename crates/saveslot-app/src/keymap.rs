//! Per-platform key bindings. Key contexts: `Workspace`, `ConnectionManager`.

use gpui_kit::{App, KeyBinding};

use crate::actions::*;

pub const CTX_WORKSPACE: &str = "Workspace";
pub const CTX_SQL_EDITOR: &str = "SqlEditor";
pub const CTX_DATA_GRID: &str = "DataGrid";
pub const CTX_CELL_EDIT: &str = "CellEdit";
pub const CTX_DATA_FILTER: &str = "DataFilter";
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
        KeyBinding::new(m!("c"), CopySelection, Some(CTX_DATA_GRID)),
        KeyBinding::new(m!("shift-c"), CopyWithHeaders, Some(CTX_DATA_GRID)),
        KeyBinding::new("enter", EditCell, Some(CTX_DATA_GRID)),
        KeyBinding::new("f2", EditCell, Some(CTX_DATA_GRID)),
        KeyBinding::new(m!("shift-n"), SetNull, Some(CTX_DATA_GRID)),
        KeyBinding::new(m!("delete"), DeleteRow, Some(CTX_DATA_GRID)),
        KeyBinding::new(m!("insert"), InsertRow, Some(CTX_DATA_GRID)),
        KeyBinding::new(m!("s"), ApplyChanges, Some(CTX_DATA_GRID)),
        KeyBinding::new("space", ToggleBool, Some(CTX_DATA_GRID)),
        KeyBinding::new("escape", CancelCellEdit, Some(CTX_CELL_EDIT)),
        KeyBinding::new("tab", CommitAndNext, Some(CTX_CELL_EDIT)),
        KeyBinding::new("shift-tab", CommitAndPrevious, Some(CTX_CELL_EDIT)),
        KeyBinding::new("shift-up", ExtendUp, Some(CTX_DATA_GRID)),
        KeyBinding::new("shift-down", ExtendDown, Some(CTX_DATA_GRID)),
        KeyBinding::new("shift-left", ExtendLeft, Some(CTX_DATA_GRID)),
        KeyBinding::new("shift-right", ExtendRight, Some(CTX_DATA_GRID)),
        KeyBinding::new("escape", RevertFilter, Some(CTX_DATA_FILTER)),
        KeyBinding::new(m!("t"), NewQueryTab, Some(CTX_WORKSPACE)),
        KeyBinding::new(m!("enter"), RunStatement, Some(CTX_SQL_EDITOR)),
        KeyBinding::new(m!("shift-enter"), RunAll, Some(CTX_SQL_EDITOR)),
        KeyBinding::new("escape", CancelQuery, Some(CTX_SQL_EDITOR)),
        KeyBinding::new(m!("h"), ToggleHistory, Some(CTX_SQL_EDITOR)),
        KeyBinding::new("up", SidebarUp, Some(CTX_SIDEBAR)),
        KeyBinding::new("down", SidebarDown, Some(CTX_SIDEBAR)),
        KeyBinding::new("left", SidebarLeft, Some(CTX_SIDEBAR)),
        KeyBinding::new("right", SidebarRight, Some(CTX_SIDEBAR)),
        KeyBinding::new("enter", SidebarActivate, Some(CTX_SIDEBAR)),
    ]);
}
