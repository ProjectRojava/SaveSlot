//! Key bindings: one table is the source of truth for the defaults, the shortcut overlay, the
//! conflict test and the `[keybindings]` overrides from `settings.toml`.
//!
//! Key contexts: `MainWindow`, `Sidebar`, `DataGrid`, `CellEdit`, `DataFilter`, `SqlEditor`,
//! `ConnectionManager`. A key with no context is global.

use std::collections::BTreeMap;

use gpui_kit::{App, KeyBinding, KeyBindingContextPredicate};

pub const CTX_MAIN_WINDOW: &str = "MainWindow";
pub const CTX_SQL_EDITOR: &str = "SqlEditor";
pub const CTX_DATA_GRID: &str = "DataGrid";
pub const CTX_CELL_EDIT: &str = "CellEdit";
pub const CTX_DATA_FILTER: &str = "DataFilter";
/// The grid but not a text field inside it (the filter and order bars sit in the same tab): a
/// bare `space` bound on the whole tab would be taken before the field could type it.
pub const CTX_DATA_GRID_CELLS: &str = "DataGrid && !Input";
pub const CTX_SIDEBAR: &str = "Sidebar";
pub const CTX_CONNECTION_MANAGER: &str = "ConnectionManager";
pub const CTX_PALETTE: &str = "SearchPalette";
pub const CTX_FIND_BAR: &str = "FindBar";
pub const CTX_DIFF_VIEW: &str = "DiffView";
pub const CTX_PROBLEMS: &str = "Problems";

/// Back / forward: Ctrl+Alt+arrows, Cmd+[ and Cmd+] on macOS.
#[cfg(target_os = "macos")]
const BACK_KEYS: &str = "cmd-[";
#[cfg(not(target_os = "macos"))]
const BACK_KEYS: &str = "ctrl-alt-left";
#[cfg(target_os = "macos")]
const FORWARD_KEYS: &str = "cmd-]";
#[cfg(not(target_os = "macos"))]
const FORWARD_KEYS: &str = "ctrl-alt-right";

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

/// One default binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub keys: &'static str,
    /// Action name without the `saveslot::` namespace.
    pub action: &'static str,
    pub context: Option<&'static str>,
    /// Shown in the shortcut overlay.
    pub help: &'static str,
}

const fn b(
    keys: &'static str,
    action: &'static str,
    context: Option<&'static str>,
    help: &'static str,
) -> Binding {
    Binding {
        keys,
        action,
        context,
        help,
    }
}

pub const DEFAULT_BINDINGS: &[Binding] = &[
    // Global
    b(m!("q"), "Quit", None, "Quit SaveSlot"),
    b(
        m!("alt-t"),
        "ToggleTheme",
        None,
        "Switch light / dark theme",
    ),
    b("f1", "ShowShortcuts", None, "Show keyboard shortcuts"),
    b(m!("/"), "ShowShortcuts", None, "Show keyboard shortcuts"),
    b(m!(","), "OpenSettings", None, "Open settings"),
    b(m!("s"), "SaveFile", Some(CTX_SQL_EDITOR), "Save the file"),
    b(
        m!("alt-s"),
        "SaveFileAs",
        Some(CTX_SQL_EDITOR),
        "Save as a new file",
    ),
    b(
        "alt-1",
        "ToggleFiles",
        Some(CTX_MAIN_WINDOW),
        "Show the Files window",
    ),
    b(
        m!("shift-n"),
        "ShowTestNotification",
        None,
        "Show a test notification",
    ),
    // Connection manager
    b(
        m!("n"),
        "NewConnection",
        Some(CTX_CONNECTION_MANAGER),
        "New connection",
    ),
    b("enter", "Connect", Some(CTX_CONNECTION_MANAGER), "Connect"),
    b(
        m!("e"),
        "EditConnection",
        Some(CTX_CONNECTION_MANAGER),
        "Edit connection",
    ),
    b(
        m!("d"),
        "DuplicateConnection",
        Some(CTX_CONNECTION_MANAGER),
        "Duplicate connection",
    ),
    b(
        m!("shift-c"),
        "CopyConnectionString",
        Some(CTX_CONNECTION_MANAGER),
        "Copy connection string",
    ),
    b(
        "delete",
        "DeleteConnection",
        Some(CTX_CONNECTION_MANAGER),
        "Delete connection",
    ),
    b(
        "escape",
        "CancelConnect",
        Some(CTX_CONNECTION_MANAGER),
        "Cancel connecting",
    ),
    b(
        "up",
        "SelectPreviousConnection",
        Some(CTX_CONNECTION_MANAGER),
        "Previous connection",
    ),
    b(
        "down",
        "SelectNextConnection",
        Some(CTX_CONNECTION_MANAGER),
        "Next connection",
    ),
    // Main window
    b(
        m!("shift-w"),
        "Disconnect",
        Some(CTX_MAIN_WINDOW),
        "Disconnect",
    ),
    b(m!("r"), "Reconnect", Some(CTX_MAIN_WINDOW), "Reconnect"),
    b(
        m!("f"),
        "FocusSidebarFilter",
        Some(CTX_MAIN_WINDOW),
        "Filter the schema tree",
    ),
    b("f5", "Refresh", Some(CTX_MAIN_WINDOW), "Refresh"),
    b(m!("w"), "CloseTab", Some(CTX_MAIN_WINDOW), "Close tab"),
    b(
        m!("shift-pageup"),
        "MoveTabLeft",
        Some(CTX_MAIN_WINDOW),
        "Move tab left",
    ),
    b(
        m!("shift-pagedown"),
        "MoveTabRight",
        Some(CTX_MAIN_WINDOW),
        "Move tab right",
    ),
    b(
        m!("t"),
        "NewQueryTab",
        Some(CTX_MAIN_WINDOW),
        "New query tab",
    ),
    b(m!("n"), "GoToObject", Some(CTX_MAIN_WINDOW), "Go to object"),
    b(
        "f11",
        "ToggleBookmark",
        Some(CTX_SQL_EDITOR),
        "Add or remove a bookmark",
    ),
    b(
        "f11",
        "ToggleBookmark",
        Some(CTX_SIDEBAR),
        "Bookmark the object",
    ),
    b(
        m!("f11"),
        "ToggleMnemonicBookmark",
        Some(CTX_SQL_EDITOR),
        "Bookmark with a digit or letter",
    ),
    b(
        "shift-f11",
        "ShowBookmarks",
        Some(CTX_MAIN_WINDOW),
        "Show bookmarks",
    ),
    b(
        m!("shift-n"),
        "GoToFile",
        Some(CTX_MAIN_WINDOW),
        "Go to file",
    ),
    b(
        m!("alt-shift-n"),
        "GoToSymbol",
        Some(CTX_MAIN_WINDOW),
        "Go to symbol in the workspace's files",
    ),
    b(
        m!("shift-a"),
        "FindAction",
        Some(CTX_MAIN_WINDOW),
        "Find action",
    ),
    b(
        m!("k"),
        "SearchEverywhere",
        Some(CTX_MAIN_WINDOW),
        "Search everywhere (also: press Shift twice)",
    ),
    b(
        m!("shift-f"),
        "SearchSources",
        Some(CTX_MAIN_WINDOW),
        "Search in view, routine and trigger sources",
    ),
    b(BACK_KEYS, "NavigateBack", Some(CTX_MAIN_WINDOW), "Back"),
    b(
        FORWARD_KEYS,
        "NavigateForward",
        Some(CTX_MAIN_WINDOW),
        "Forward",
    ),
    // Search palette
    b("up", "PaletteUp", Some(CTX_PALETTE), "Previous result"),
    b("down", "PaletteDown", Some(CTX_PALETTE), "Next result"),
    b("tab", "PaletteNextTab", Some(CTX_PALETTE), "Next tab"),
    b(
        "shift-tab",
        "PalettePreviousTab",
        Some(CTX_PALETTE),
        "Previous tab",
    ),
    // Schema tree
    b("up", "SidebarUp", Some(CTX_SIDEBAR), "Previous item"),
    b("down", "SidebarDown", Some(CTX_SIDEBAR), "Next item"),
    b(
        "left",
        "SidebarLeft",
        Some(CTX_SIDEBAR),
        "Collapse / go to parent",
    ),
    b("right", "SidebarRight", Some(CTX_SIDEBAR), "Expand"),
    b(
        "enter",
        "SidebarActivate",
        Some(CTX_SIDEBAR),
        "Open the selected item",
    ),
    b(
        "ctrl-q",
        "ShowDocumentation",
        Some(CTX_SIDEBAR),
        "Quick documentation",
    ),
    b(
        "alt-f7",
        "FindUsages",
        Some(CTX_SIDEBAR),
        "Find usages and rename",
    ),
    // The Problems tab of a DDL folder
    b(
        "up",
        "PreviousProblem",
        Some(CTX_PROBLEMS),
        "Previous problem",
    ),
    b("down", "NextProblem", Some(CTX_PROBLEMS), "Next problem"),
    b(
        "enter",
        "OpenProblem",
        Some(CTX_PROBLEMS),
        "Open the file of the problem",
    ),
    // Data grid
    b(
        m!("b"),
        "GoToReferencedRow",
        Some(CTX_DATA_GRID),
        "Go to the row a foreign-key cell references",
    ),
    b(
        m!("c"),
        "CopySelection",
        Some(CTX_DATA_GRID),
        "Copy selection",
    ),
    b(
        m!("shift-c"),
        "CopyWithHeaders",
        Some(CTX_DATA_GRID),
        "Copy selection with headers",
    ),
    b(
        "shift-up",
        "ExtendUp",
        Some(CTX_DATA_GRID),
        "Extend selection up",
    ),
    b(
        "shift-down",
        "ExtendDown",
        Some(CTX_DATA_GRID),
        "Extend selection down",
    ),
    b(
        "shift-left",
        "ExtendLeft",
        Some(CTX_DATA_GRID),
        "Extend selection left",
    ),
    b(
        "shift-right",
        "ExtendRight",
        Some(CTX_DATA_GRID),
        "Extend selection right",
    ),
    b("enter", "EditCell", Some(CTX_DATA_GRID), "Edit the cell"),
    b("f2", "EditCell", Some(CTX_DATA_GRID), "Edit the cell"),
    b(
        "shift-enter",
        "OpenCellEditor",
        Some(CTX_DATA_GRID),
        "Edit the cell in the value editor",
    ),
    b(
        m!("shift-n"),
        "SetNull",
        Some(CTX_DATA_GRID),
        "Set the cell to NULL",
    ),
    b(
        m!("delete"),
        "DeleteRow",
        Some(CTX_DATA_GRID),
        "Delete the row",
    ),
    b(
        m!("insert"),
        "InsertRow",
        Some(CTX_DATA_GRID),
        "Insert a row",
    ),
    b(
        m!("d"),
        "FillDown",
        Some(CTX_DATA_GRID),
        "Fill down: copy the top row of the selection into the rows below",
    ),
    b(
        m!("v"),
        "PasteCells",
        Some(CTX_DATA_GRID),
        "Paste into the selected cells",
    ),
    b(
        m!("shift-v"),
        "PasteAsNewRows",
        Some(CTX_DATA_GRID),
        "Paste as new rows",
    ),
    b(
        m!("f"),
        "FindInGrid",
        Some(CTX_DATA_GRID),
        "Find in the loaded rows",
    ),
    b("f3", "FindNext", Some(CTX_DATA_GRID), "Next match"),
    b(
        "shift-f3",
        "FindPrevious",
        Some(CTX_DATA_GRID),
        "Previous match",
    ),
    b(
        "escape",
        "CloseFind",
        Some(CTX_FIND_BAR),
        "Close the find bar",
    ),
    b(
        "f7",
        "NextDifference",
        Some(CTX_DIFF_VIEW),
        "Next difference",
    ),
    b(
        "shift-f7",
        "PreviousDifference",
        Some(CTX_DIFF_VIEW),
        "Previous difference",
    ),
    b(
        "shift-enter",
        "FindPrevious",
        Some(CTX_FIND_BAR),
        "Previous match",
    ),
    b(
        m!("s"),
        "ApplyChanges",
        Some(CTX_DATA_GRID),
        "Review and apply changes",
    ),
    b(
        "space",
        "ToggleBool",
        Some(CTX_DATA_GRID_CELLS),
        "Cycle a boolean: true, false, NULL",
    ),
    b(
        m!("shift-e"),
        "ExportData",
        Some(CTX_DATA_GRID),
        "Export the table",
    ),
    // In-cell editor
    b(
        "escape",
        "CancelCellEdit",
        Some(CTX_CELL_EDIT),
        "Cancel the edit",
    ),
    b(
        "tab",
        "CommitAndNext",
        Some(CTX_CELL_EDIT),
        "Commit and edit the next cell",
    ),
    b(
        "shift-tab",
        "CommitAndPrevious",
        Some(CTX_CELL_EDIT),
        "Commit and edit the previous cell",
    ),
    // Filter bar
    b(
        "escape",
        "RevertFilter",
        Some(CTX_DATA_FILTER),
        "Revert to the applied filter",
    ),
    // SQL editor
    b(
        m!("enter"),
        "RunStatement",
        Some(CTX_SQL_EDITOR),
        "Run the statement under the cursor",
    ),
    b(
        m!("alt-i"),
        "RunInnerQuery",
        Some(CTX_SQL_EDITOR),
        "Run the subquery or WITH query under the cursor on its own",
    ),
    b(
        m!("shift-enter"),
        "RunAll",
        Some(CTX_SQL_EDITOR),
        "Run the whole script",
    ),
    b(
        m!("alt-shift-enter"),
        "DryRun",
        Some(CTX_SQL_EDITOR),
        "Run in a transaction and roll it back (dry run)",
    ),
    b(
        m!("ctrl-alt-e"),
        "Explain",
        Some(CTX_SQL_EDITOR),
        "Show the query plan of the statement without running it",
    ),
    b(
        m!("ctrl-alt-shift-e"),
        "ExplainAnalyze",
        Some(CTX_SQL_EDITOR),
        "Run the statement and show the plan with real timings (writes are rolled back)",
    ),
    b(
        m!("alt-l"),
        "FormatSql",
        Some(CTX_SQL_EDITOR),
        "Format the selection, or the whole script",
    ),
    b(
        "alt-up",
        "ExtendSelection",
        Some(CTX_SQL_EDITOR),
        "Extend the selection to the enclosing clause or statement",
    ),
    b(
        "alt-down",
        "ShrinkSelection",
        Some(CTX_SQL_EDITOR),
        "Shrink the selection again",
    ),
    b(
        m!("alt-/"),
        "ToggleLineComment",
        Some(CTX_SQL_EDITOR),
        "Comment or uncomment the lines",
    ),
    b(
        m!("shift-/"),
        "ToggleBlockComment",
        Some(CTX_SQL_EDITOR),
        "Wrap the selection in a block comment, or unwrap it",
    ),
    b(
        m!("d"),
        "DuplicateLine",
        Some(CTX_SQL_EDITOR),
        "Duplicate the line or selection",
    ),
    b(
        m!("alt-shift-up"),
        "MoveStatementUp",
        Some(CTX_SQL_EDITOR),
        "Move the statement up",
    ),
    b(
        m!("alt-shift-down"),
        "MoveStatementDown",
        Some(CTX_SQL_EDITOR),
        "Move the statement down",
    ),
    b(
        m!("shift-j"),
        "JoinLines",
        Some(CTX_SQL_EDITOR),
        "Join lines",
    ),
    b(
        m!("shift-u"),
        "ToggleCase",
        Some(CTX_SQL_EDITOR),
        "Toggle upper and lower case of the selection",
    ),
    b(
        m!("alt-shift-u"),
        "ToUpperCase",
        Some(CTX_SQL_EDITOR),
        "Upper-case the selection or word",
    ),
    b(
        m!("alt-shift-l"),
        "ToLowerCase",
        Some(CTX_SQL_EDITOR),
        "Lower-case the selection or word",
    ),
    b(
        m!("b"),
        "GoToDeclaration",
        Some(CTX_SQL_EDITOR),
        "Go to the declaration of the name",
    ),
    b(
        "tab",
        "ExpandTemplate",
        // As specific as the editor's own `tab` binding, and registered after it, so this one
        // answers; it hands the key back as an indent when no template is spelled.
        Some("SqlEditor > Input"),
        "Expand the template before the caret",
    ),
    b(
        "ctrl-q",
        "ShowDocumentation",
        Some(CTX_SQL_EDITOR),
        "Quick documentation for the name",
    ),
    b(
        m!("alt-shift-["),
        "FoldAll",
        Some(CTX_SQL_EDITOR),
        "Fold all statements and subqueries",
    ),
    b(
        m!("alt-shift-]"),
        "UnfoldAll",
        Some(CTX_SQL_EDITOR),
        "Unfold everything",
    ),
    b(
        m!("space"),
        "TriggerCompletion",
        Some(CTX_SQL_EDITOR),
        "Show completions",
    ),
    b(
        "escape",
        "CancelQuery",
        Some(CTX_SQL_EDITOR),
        "Cancel the running query",
    ),
    b(
        "alt-enter",
        "ShowCodeActions",
        Some(CTX_SQL_EDITOR),
        "Show quick fixes and code actions",
    ),
    b(
        m!("alt-enter"),
        "CommitTransaction",
        Some(CTX_SQL_EDITOR),
        "Commit the open transaction",
    ),
    b(
        m!("h"),
        "ToggleQueryHistory",
        Some(CTX_SQL_EDITOR),
        "Show or hide the query history",
    ),
];

/// Names of actions that were renamed, with the name they have now. Shortcuts saved under the old
/// one keep working, so an entry is never removed.
pub const ALIASES: &[(&str, &str)] = &[
    ("ToggleHistory", "ToggleQueryHistory"),
    ("ShowHistory", "ShowFileHistory"),
    ("DiffWithHead", "CompareWithHead"),
    ("MaintenanceDialog", "RunMaintenance"),
    ("CockroachJobDialog", "RunCockroachJob"),
    ("VirtualKeys", "EditVirtualKeys"),
    ("QuickDocumentation", "ShowDocumentation"),
    ("QuickFilterColumn", "FilterColumn"),
    ("SelectStarQuery", "NewSelectQuery"),
];

/// Actions that are deliberately reachable only from a menu, a button or a dialog.
/// Actions that carry data (a template name), so they come only from menus that fill it in; they
/// are neither bound nor listed in Find action, where they would have nothing to act on.
#[cfg(test)]
pub const DATA_ACTIONS: &[&str] = &["CopyAsTemplate"];

pub const UNBOUND_ACTIONS: &[(&str, &str)] = &[
    ("ShowProblems", "status bar of a DDL folder"),
    ("CompareWithHead", "compare button of the editor toolbar"),
    (
        "ShowFileHistory",
        "clock button of the editor toolbar and the Files window's context menu",
    ),
    (
        "NewFolder",
        "button and folder context menu in the connection list",
    ),
    ("RenameFolder", "folder context menu in the connection list"),
    ("DeleteFolder", "folder context menu in the connection list"),
    (
        "CycleFolderColor",
        "folder context menu in the connection list",
    ),
    (
        "MoveToFolder",
        "connection context menu in the connection list",
    ),
    ("TestConnection", "button in the connection form"),
    ("ForcePanic", "developer crash-handler check"),
    ("BackToConnections", "button; Disconnect has the shortcut"),
    ("RollbackTransaction", "toolbar button in the query tab"),
    ("SetDefault", "cell context menu"),
    ("CloneRow", "cell context menu"),
    ("SetSelectionValue", "cell context menu"),
    ("ToggleAutoSubmit", "toolbar toggle in the data tab"),
    ("RevertCell", "cell context menu"),
    ("RevertRow", "cell context menu"),
    ("DiscardChanges", "toolbar button"),
    ("CommitCellEdit", "Enter inside the cell editor"),
    ("CopyAsCsv", "grid context menu"),
    ("CopyAsMarkdown", "grid context menu"),
    ("CopyAsSqlInsert", "grid context menu"),
    ("CopyAsSqlUpdate", "grid context menu"),
    ("CopyAsSqlWhere", "grid context menu"),
    ("CopyAsJsonLines", "grid context menu"),
    ("CopyAsXml", "grid context menu"),
    ("CopyAsHtml", "grid context menu"),
    ("CopyAsSqlUpsert", "grid context menu"),
    (
        "ChooseColumns",
        "grid context menu and the data tab toolbar",
    ),
    ("FormatColumn", "grid context menu"),
    ("FreezeColumns", "grid context menu"),
    ("UnfreezeColumns", "grid context menu"),
    ("HideColumn", "grid context menu"),
    ("CopyAsJson", "grid context menu"),
    ("CopyAsSqlIn", "grid context menu"),
    ("FilterEqual", "grid context menu"),
    ("FilterNotEqual", "grid context menu"),
    ("FilterLess", "grid context menu"),
    ("FilterGreater", "grid context menu"),
    ("FilterStartsWith", "grid context menu"),
    ("FilterIsNull", "grid context menu"),
    ("FilterIsNotNull", "grid context menu"),
    ("FilterInSelection", "grid context menu"),
    ("ClearValueFilters", "grid context menu"),
    ("FilterColumn", "grid context menu"),
    ("ShowReferencingRows", "grid context menu"),
    ("InspectCell", "grid context menu"),
    ("ToggleHiddenColumns", "status bar button"),
    ("CountExact", "status bar button"),
    ("CancelLoad", "status bar button"),
    ("OpenData", "tree context menu"),
    ("OpenStructure", "tree context menu"),
    ("CopyName", "tree context menu"),
    ("CopyQualifiedName", "tree context menu"),
    ("NewSelectQuery", "tree context menu"),
    ("ExportRelation", "tree context menu"),
    ("ExportSchemaTables", "tree context menu (schema)"),
    ("ImportIntoTable", "tree context menu (table)"),
    ("ImportIntoNewTable", "tree context menu (schema)"),
    (
        "CopyRelationTo",
        "tree context menu (table) and dragging a table onto a schema",
    ),
    ("CopySchemaTablesTo", "tree context menu (schema)"),
    ("DumpDatabase", "tree context menu (database)"),
    ("DumpSchema", "tree context menu (schema)"),
    ("RestoreDatabase", "tree context menu (database)"),
    ("RunSqlScript", "tree context menu (database)"),
    ("SearchData", "tree context menu (database, schema)"),
    ("GenerateTestData", "tree context menu (table)"),
    ("RunMaintenance", "tree context menu (table)"),
    ("EditGrants", "tree context menu (table, schema)"),
    ("RunCockroachJob", "tree context menu (table)"),
    ("EditTemplates", "grid context menu and Export dialog"),
    ("ShowSource", "tree context menu"),
    ("CopyDdl", "tree context menu"),
    ("ToggleFavorite", "tree context menu"),
    ("ShowDependencies", "tree context menu"),
    ("EditComment", "tree context menu"),
    ("DropObject", "tree context menu"),
    ("NewTable", "tree context menu (schema)"),
    ("ModifyTable", "tree context menu (table)"),
    ("GenerateSql", "tree context menu (schema, object)"),
    ("CompareSchema", "tree context menu (schema)"),
    ("ShowDiagram", "tree context menu (schema, table)"),
    ("SaveSnapshot", "tree context menu (schema)"),
    ("EditVirtualKeys", "tree context menu (table)"),
    ("EditSource", "tree context menu (function, trigger, rule)"),
    ("NewFunction", "tree context menu (schema)"),
    ("NewProcedure", "tree context menu (schema)"),
    ("NewTrigger", "tree context menu (table)"),
    ("NewRule", "tree context menu (table)"),
    ("NewView", "tree context menu (schema)"),
    ("NewMaterializedView", "tree context menu (schema)"),
    ("NewIndex", "tree context menu (table)"),
    ("NewSequence", "tree context menu (schema)"),
    ("NewEnum", "tree context menu (schema)"),
    ("NewComposite", "tree context menu (schema)"),
    ("NewDomain", "tree context menu (schema)"),
    ("NewSchema", "tree context menu (database)"),
    ("NewExtension", "tree context menu (database)"),
    ("ManageRoles", "tree context menu (database)"),
    ("ModifyObject", "tree context menu"),
    ("OpenInfo", "tree context menu"),
    ("ReadSchemaNames", "schema context menu"),
    ("ReadSchemaStructure", "schema context menu"),
    ("ReadSchemaSources", "schema context menu"),
    ("ResetSchemaLevel", "schema context menu"),
    ("ShowAbout", "settings dialog, Help menu"),
    ("ReportBug", "About dialog, Help menu"),
    ("OpenFolder", "connections toolbar, File menu"),
    ("CloseWorkspace", "connections toolbar, File menu"),
];

/// Actions that need a server: a data source that only has files (no
/// [`Capabilities::RUNS_STATEMENTS`](saveslot_core::Capabilities)) neither lists nor does them.
pub const NEEDS_SERVER: &[&str] = &[
    // Rows and cells.
    "CopySelection",
    "EditCell",
    "SetNull",
    "SetDefault",
    "RevertCell",
    "RevertRow",
    "DeleteRow",
    "InsertRow",
    "FillDown",
    "CloneRow",
    "PasteCells",
    "PasteAsNewRows",
    "SetSelectionValue",
    "ToggleAutoSubmit",
    "ApplyChanges",
    "DiscardChanges",
    "ToggleBool",
    "CancelCellEdit",
    "CommitCellEdit",
    "CommitAndNext",
    "CommitAndPrevious",
    "OpenCellEditor",
    "CopyWithHeaders",
    "CopyAsCsv",
    "CopyAsJson",
    "CopyAsSqlIn",
    "CopyAsMarkdown",
    "CopyAsSqlInsert",
    "CopyAsSqlUpdate",
    "CopyAsSqlWhere",
    "CopyAsJsonLines",
    "CopyAsXml",
    "CopyAsHtml",
    "CopyAsSqlUpsert",
    "CopyAsTemplate",
    "ChooseColumns",
    "FormatColumn",
    "FreezeColumns",
    "UnfreezeColumns",
    "HideColumn",
    "FindInGrid",
    "FindNext",
    "FindPrevious",
    "CloseFind",
    "FilterEqual",
    "FilterNotEqual",
    "FilterLess",
    "FilterGreater",
    "FilterStartsWith",
    "FilterIsNull",
    "FilterIsNotNull",
    "FilterInSelection",
    "ClearValueFilters",
    "FilterColumn",
    "GoToReferencedRow",
    "ShowReferencingRows",
    "InspectCell",
    "ToggleHiddenColumns",
    "CountExact",
    "CancelLoad",
    "RevertFilter",
    "ExtendUp",
    "ExtendDown",
    "ExtendLeft",
    "ExtendRight",
    "ExportData",
    // Running, transactions and the connection.
    "RunStatement",
    "RunAll",
    "RunInnerQuery",
    "DryRun",
    "Explain",
    "ExplainAnalyze",
    "CancelQuery",
    "CommitTransaction",
    "RollbackTransaction",
    "Reconnect",
    // The explorer.
    "OpenData",
    "OpenStructure",
    "OpenInfo",
    "NewSelectQuery",
    "ExportRelation",
    "ExportSchemaTables",
    "ImportIntoTable",
    "ImportIntoNewTable",
    "CopyRelationTo",
    "CopySchemaTablesTo",
    "DumpDatabase",
    "DumpSchema",
    "RestoreDatabase",
    "RunSqlScript",
    "SearchData",
    "GenerateTestData",
    "RunMaintenance",
    "EditGrants",
    "RunCockroachJob",
    "ManageRoles",
    "EditComment",
    "DropObject",
    "ModifyTable",
    "ModifyObject",
    "EditSource",
    "NewTable",
    "NewFunction",
    "NewProcedure",
    "NewTrigger",
    "NewRule",
    "NewSchema",
    "NewExtension",
    "NewView",
    "NewMaterializedView",
    "NewSequence",
    "NewEnum",
    "NewComposite",
    "NewDomain",
    "NewIndex",
    "ReadSchemaNames",
    "ReadSchemaStructure",
    "ReadSchemaSources",
    "ResetSchemaLevel",
];

/// Actions that do their work without a server, from files, from the structure SaveSlot has read or
/// in the app itself. Only here so that every action is in one of the two lists.
#[cfg(test)]
pub const WORKS_WITHOUT_SERVER: &[&str] = &[
    "Quit",
    "NewConnection",
    "EditConnection",
    "DuplicateConnection",
    "CopyConnectionString",
    "DeleteConnection",
    "NewFolder",
    "RenameFolder",
    "DeleteFolder",
    "CycleFolderColor",
    "MoveToFolder",
    "TestConnection",
    "Connect",
    "CancelConnect",
    "SelectPreviousConnection",
    "SelectNextConnection",
    "Disconnect",
    "BackToConnections",
    "ToggleTheme",
    "ShowTestNotification",
    "ForcePanic",
    "FocusSidebarFilter",
    "NewQueryTab",
    "FormatSql",
    "ExtendSelection",
    "ShrinkSelection",
    "ToggleLineComment",
    "ToggleBlockComment",
    "DuplicateLine",
    "MoveStatementUp",
    "MoveStatementDown",
    "JoinLines",
    "ToggleCase",
    "ToUpperCase",
    "ToLowerCase",
    "GoToDeclaration",
    "FoldAll",
    "UnfoldAll",
    "TriggerCompletion",
    "ShowCodeActions",
    "ToggleQueryHistory",
    "NextDifference",
    "PreviousDifference",
    "Refresh",
    "CopyName",
    "CopyQualifiedName",
    "FindUsages",
    "ExpandTemplate",
    "EditTemplates",
    "ShowSource",
    "CopyDdl",
    "ToggleFavorite",
    "ShowDocumentation",
    "GoToObject",
    "FindAction",
    "SearchEverywhere",
    "GoToFile",
    "GoToSymbol",
    "ToggleBookmark",
    "ToggleMnemonicBookmark",
    "ShowBookmarks",
    "SearchSources",
    "NavigateBack",
    "NavigateForward",
    "PaletteUp",
    "PaletteDown",
    "PaletteNextTab",
    "PalettePreviousTab",
    "ShowDependencies",
    "ShowProblems",
    "PreviousProblem",
    "NextProblem",
    "OpenProblem",
    "GenerateSql",
    "CompareSchema",
    "ShowDiagram",
    "EditVirtualKeys",
    "SaveSnapshot",
    "ShowShortcuts",
    "OpenSettings",
    "OpenFolder",
    "CloseWorkspace",
    "ToggleFiles",
    "SaveFile",
    "SaveFileAs",
    "ShowFileHistory",
    "CompareWithHead",
    "ShowAbout",
    "ReportBug",
    "CloseTab",
    "MoveTabLeft",
    "MoveTabRight",
    "SidebarUp",
    "SidebarDown",
    "SidebarLeft",
    "SidebarRight",
    "SidebarActivate",
];

/// Actions of what only a data source without a server has: one with a server does not list them.
/// They are among [`WORKS_WITHOUT_SERVER`] as well.
pub const ONLY_WITHOUT_SERVER: &[&str] = &[
    "ShowProblems",
    "PreviousProblem",
    "NextProblem",
    "OpenProblem",
];

/// Whether `action` (its name without `saveslot::`) is one of [`NEEDS_SERVER`].
pub fn needs_server(action: &str) -> bool {
    NEEDS_SERVER.contains(&action)
}

/// One entry of "Find Action": every action with the keys it is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEntry {
    /// Name without the `saveslot::` namespace.
    pub action: &'static str,
    /// `CopyQualifiedName` → "Copy qualified name".
    pub title: String,
    /// Display form of each chord, overrides from `settings.toml` included.
    pub keys: Vec<String>,
    /// Where the action is available (the key context, or how it is reached when unbound).
    pub where_: String,
}

/// `CopyQualifiedName` → "Copy qualified name".
pub fn humanize(action: &str) -> String {
    let mut out = String::new();
    for (i, c) in action.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Every action, bound ones first by title, then the unbound ones.
pub fn action_entries(overrides: &BTreeMap<String, String>) -> Vec<ActionEntry> {
    let mut out: Vec<ActionEntry> = Vec::new();
    for d in DEFAULT_BINDINGS {
        match out.iter_mut().find(|e| e.action == d.action) {
            Some(e) => e.keys.push(display_keys(d.keys)),
            None => out.push(ActionEntry {
                action: d.action,
                title: humanize(d.action),
                keys: vec![display_keys(d.keys)],
                where_: context_title(d.context).to_owned(),
            }),
        }
    }
    for (chord, action) in overrides {
        if let Some(e) = out.iter_mut().find(|e| e.action == action.as_str()) {
            e.keys.push(display_keys(chord));
        }
    }
    for (action, how) in UNBOUND_ACTIONS {
        if !out.iter().any(|e| e.action == *action) {
            out.push(ActionEntry {
                action,
                title: humanize(action),
                keys: Vec::new(),
                where_: (*how).to_owned(),
            });
        }
    }
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

/// Human name of a key context for the overlay.
pub fn context_title(ctx: Option<&str>) -> &'static str {
    match ctx {
        None => "Everywhere",
        Some(CTX_CONNECTION_MANAGER) => "Connections",
        Some(CTX_MAIN_WINDOW) => "Main window",
        Some(CTX_SIDEBAR) => "Schema tree",
        Some(CTX_PALETTE) => "Search",
        Some(CTX_DATA_GRID | CTX_DATA_GRID_CELLS) => "Data grid",
        Some(CTX_CELL_EDIT) => "While editing a cell",
        Some(CTX_DATA_FILTER) => "Filter bar",
        Some(CTX_SQL_EDITOR) => "SQL editor",
        Some(CTX_DIFF_VIEW) => "Comparison",
        Some(CTX_PROBLEMS) => "Problems of a DDL folder",
        Some(_) => "Other",
    }
}

/// A key as people read it: `ctrl-shift-e` → `Ctrl+Shift+E`.
pub fn display_keys(keys: &str) -> String {
    keys.split('-')
        .map(|p| match p {
            "ctrl" => "Ctrl".to_owned(),
            "cmd" => "Cmd".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "pageup" => "PageUp".to_owned(),
            "pagedown" => "PageDown".to_owned(),
            p if p.len() > 1 => {
                let mut c = p.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
            p => p.to_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Is `keys` a sequence of real chords (`ctrl-shift-e`, `g d`)? GPUI accepts any word as a key, so a
/// typo like `ctrl-alt-wx` would silently bind nothing useful.
pub fn chord_problem(keys: &str) -> Option<String> {
    const NAMED: &[&str] = &[
        "enter",
        "escape",
        "tab",
        "space",
        "backspace",
        "delete",
        "insert",
        "home",
        "end",
        "pageup",
        "pagedown",
        "up",
        "down",
        "left",
        "right",
    ];
    if keys.trim().is_empty() {
        return Some("no key given".into());
    }
    for chord in keys.split_whitespace() {
        let mut parts: Vec<&str> = chord.split('-').collect();
        // A literal `-` key ends the chord (`ctrl--`).
        let key = if chord == "-" {
            parts.clear();
            "-"
        } else if chord.ends_with("--") {
            parts.truncate(parts.len().saturating_sub(2));
            "-"
        } else {
            parts.pop().unwrap_or_default()
        };
        for m in &parts {
            if ![
                "ctrl",
                "alt",
                "shift",
                "cmd",
                "super",
                "win",
                "fn",
                "secondary",
            ]
            .contains(m)
            {
                return Some(format!("unknown modifier `{m}` in `{chord}`"));
            }
        }
        let is_function = key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n));
        if !(key.chars().count() == 1 || NAMED.contains(&key) || is_function) {
            return Some(format!("unknown key `{key}` in `{chord}`"));
        }
    }
    None
}

fn build(cx: &App, keys: &str, action: &str, context: Option<&str>) -> Result<KeyBinding, String> {
    if let Some(p) = chord_problem(keys) {
        return Err(p);
    }
    let name = ALIASES
        .iter()
        .find(|(old, _)| *old == action)
        .map_or(action, |(_, new)| new);
    let act = cx
        .build_action(&format!("saveslot::{name}"), None)
        .map_err(|_| format!("`{action}` is not an action"))?;
    let predicate = match context {
        Some(c) => Some(std::rc::Rc::new(
            KeyBindingContextPredicate::parse(c).map_err(|e| format!("context `{c}`: {e}"))?,
        )),
        None => None,
    };
    KeyBinding::load(keys, act, predicate, false, None, cx)
        .map_err(|e| format!("`{keys}` is not a valid key: {e}"))
}

pub fn bind_keys(cx: &mut App) {
    let built: Vec<KeyBinding> = DEFAULT_BINDINGS
        .iter()
        .filter_map(|d| match build(cx, d.keys, d.action, d.context) {
            Ok(k) => Some(k),
            Err(e) => {
                tracing::error!("default key binding {} → {}: {e}", d.keys, d.action);
                None
            }
        })
        .collect();
    cx.bind_keys(built);
}

/// Problems with the default table: names that are not actions, bad keys or bad contexts.
#[cfg(test)]
pub fn validate_defaults(cx: &App) -> Vec<String> {
    DEFAULT_BINDINGS
        .iter()
        .filter_map(|d| build(cx, d.keys, d.action, d.context).err())
        .collect()
}

/// Apply `[keybindings]` from `settings.toml` after the defaults (chord → action name). Overrides are
/// global; they win over a default only where GPUI's context rules let them. Returns a description
/// of every entry that could not be applied.
pub fn apply_overrides(cx: &mut App, overrides: &BTreeMap<String, String>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut built = Vec::new();
    for (keys, action) in overrides {
        match build(cx, keys, action, None) {
            Ok(k) => built.push(k),
            Err(e) => problems.push(format!("{keys} = \"{action}\": {e}")),
        }
    }
    cx.bind_keys(built);
    problems
}

#[cfg(test)]
/// Pairs of defaults that claim the same keys in the same context for different actions.
pub fn conflicts(bindings: &[Binding]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, a) in bindings.iter().enumerate() {
        for c in &bindings[i + 1..] {
            if a.keys == c.keys && a.context == c.context && a.action != c.action {
                out.push(format!(
                    "{} in {}: {} and {}",
                    a.keys,
                    context_title(a.context),
                    a.action,
                    c.action
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_actions_share_keys_in_one_context() {
        assert_eq!(conflicts(DEFAULT_BINDINGS), Vec::<String>::new());
    }

    #[test]
    fn the_conflict_check_catches_a_clash() {
        let clash = [
            b("ctrl-x", "A", Some("C"), ""),
            b("ctrl-x", "B", Some("C"), ""),
            b("ctrl-x", "B", Some("D"), ""),
        ];
        assert_eq!(conflicts(&clash).len(), 1);
    }

    #[test]
    fn keys_overlapping_across_contexts_are_the_known_ones() {
        // The same chord in different contexts is how GPUI scopes keys: the innermost focused context
        // wins. This list is the audit: a new overlap has to be added here on purpose.
        let mut overlaps: Vec<(&str, Vec<&str>)> = Vec::new();
        for (i, a) in DEFAULT_BINDINGS.iter().enumerate() {
            for c in &DEFAULT_BINDINGS[i + 1..] {
                if a.keys == c.keys && a.context != c.context {
                    let mut ctxs = vec![context_title(a.context), context_title(c.context)];
                    ctxs.sort_unstable();
                    match overlaps.iter_mut().find(|(k, _)| *k == a.keys) {
                        Some((_, v)) => {
                            v.extend(ctxs);
                            v.sort_unstable();
                            v.dedup();
                        }
                        None => overlaps.push((a.keys, ctxs)),
                    }
                }
            }
        }
        overlaps.sort();
        let names: Vec<&str> = overlaps.iter().map(|(k, _)| *k).collect();
        // `ctrl-q` is Quit on Linux/Windows and Quick documentation while the explorer has focus
        // (the roadmap's key); the focused context wins.
        // The search palette's arrows and tab keys apply only while the palette has focus.
        let known = [
            "enter",
            "escape",
            // Bookmark the caret's line (editor) and the selected object (explorer).
            "f11",
            m!("shift-n"),
            "ctrl-q",
            m!("d"),
            m!("n"),
            // Save the file (SQL editor) and apply changes (a result grid inside it, focused).
            m!("s"),
            // Copy connection string (connection list) and Copy with headers (data grid).
            m!("shift-c"),
            // "Go to": declaration (SQL editor) and referenced row (data grid).
            m!("b"),
            // Filter the schema tree (main window) and find in the grid (data grid, focused).
            m!("f"),
            // Open the value editor (data grid) and previous match (find bar, inside the grid).
            "shift-enter",
            "tab",
            "up",
            "down",
            "shift-tab",
        ];
        for n in &names {
            assert!(known.contains(n), "unreviewed overlapping chord: {n}");
        }
    }

    #[test]
    fn find_action_lists_every_action_once_with_its_keys() {
        let none = BTreeMap::new();
        let all = action_entries(&none);
        let mut names: Vec<&str> = all.iter().map(|e| e.action).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "an action is listed twice");
        let find = all.iter().find(|e| e.action == "FindAction").unwrap();
        assert_eq!(find.title, "Find action");
        assert!(find.keys.iter().any(|k| k.contains("Shift+A")));
        assert!(
            all.iter()
                .any(|e| e.action == "CopyDdl" && e.keys.is_empty())
        );
        let mut o = BTreeMap::new();
        o.insert("ctrl-alt-f".to_owned(), "FindAction".to_owned());
        let with = action_entries(&o);
        let f = with.iter().find(|e| e.action == "FindAction").unwrap();
        assert!(f.keys.iter().any(|k| k == "Ctrl+Alt+F"));
        assert_eq!(humanize("OpenData"), "Open data");
    }

    #[test]
    fn chords_are_checked() {
        for ok in [
            "ctrl-shift-e",
            "f1",
            "escape",
            "ctrl-/",
            "ctrl-,",
            "g d",
            "ctrl--",
            "alt-pageup",
            "f24",
        ] {
            assert_eq!(chord_problem(ok), None, "{ok}");
        }
        for bad in ["", "not a key", "ctrl-alt-wx", "hyper-x", "f25", "ctrl-"] {
            assert!(chord_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn every_default_chord_is_valid() {
        for d in DEFAULT_BINDINGS {
            assert_eq!(chord_problem(d.keys), None, "{}", d.keys);
        }
    }

    #[test]
    fn keys_are_readable() {
        assert_eq!(display_keys("ctrl-shift-e"), "Ctrl+Shift+E");
        assert_eq!(display_keys("f5"), "F5");
        assert_eq!(display_keys("ctrl-pageup"), "Ctrl+PageUp");
        assert_eq!(display_keys("escape"), "Escape");
    }
}
