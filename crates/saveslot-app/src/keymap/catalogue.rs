//! Every command people can run: where it works, what it does, and how to reach it without a
//! shortcut. The names are part of `keymap.toml`, so a renamed command keeps its old name in
//! [`ALIASES`].

use saveslot_core::keymap::{Area, Catalogue, Command};

type Places = &'static [(Area, &'static str)];

const fn command(name: &'static str, places: Places, reached: &'static str) -> Command {
    Command {
        name,
        places,
        reached,
        assignable: true,
    }
}

/// A command whose key cannot be changed.
const fn fixed(name: &'static str, places: Places, reached: &'static str) -> Command {
    Command {
        assignable: false,
        ..command(name, places, reached)
    }
}

pub static CATALOGUE: Catalogue = Catalogue {
    commands: COMMANDS,
    aliases: ALIASES,
    meant: MEANT,
};

static COMMANDS: &[Command] = &[
    command("Quit", &[(Area::Everywhere, "Quit SaveSlot")], ""),
    command(
        "ToggleTheme",
        &[(Area::Everywhere, "Switch light / dark theme")],
        "",
    ),
    command(
        "ShowShortcuts",
        &[(Area::Everywhere, "Show keyboard shortcuts")],
        "",
    ),
    command("OpenSettings", &[(Area::Everywhere, "Open settings")], ""),
    command("SaveFile", &[(Area::SqlEditor, "Save the file")], ""),
    command("SaveFileAs", &[(Area::SqlEditor, "Save as a new file")], ""),
    command(
        "ToggleFiles",
        &[(Area::MainWindow, "Show the Files window")],
        "",
    ),
    command(
        "NewConnection",
        &[(Area::Connections, "New connection")],
        "",
    ),
    command("Connect", &[(Area::Connections, "Connect")], ""),
    command(
        "EditConnection",
        &[(Area::Connections, "Edit connection")],
        "",
    ),
    command(
        "DuplicateConnection",
        &[(Area::Connections, "Duplicate connection")],
        "",
    ),
    command(
        "CopyConnectionString",
        &[(Area::Connections, "Copy connection string")],
        "",
    ),
    command(
        "DeleteConnection",
        &[(Area::Connections, "Delete connection")],
        "",
    ),
    command(
        "CancelConnect",
        &[(Area::Connections, "Cancel connecting")],
        "",
    ),
    command(
        "SelectPreviousConnection",
        &[(Area::Connections, "Previous connection")],
        "",
    ),
    command(
        "SelectNextConnection",
        &[(Area::Connections, "Next connection")],
        "",
    ),
    command("Disconnect", &[(Area::MainWindow, "Disconnect")], ""),
    command("Reconnect", &[(Area::MainWindow, "Reconnect")], ""),
    command(
        "FocusSidebarFilter",
        &[(Area::MainWindow, "Filter the schema tree")],
        "",
    ),
    command("Refresh", &[(Area::MainWindow, "Refresh")], ""),
    command("CloseTab", &[(Area::MainWindow, "Close tab")], ""),
    command("MoveTabLeft", &[(Area::MainWindow, "Move tab left")], ""),
    command("MoveTabRight", &[(Area::MainWindow, "Move tab right")], ""),
    command("NewQueryTab", &[(Area::MainWindow, "New query tab")], ""),
    command("GoToObject", &[(Area::MainWindow, "Go to object")], ""),
    command(
        "ToggleBookmark",
        &[
            (Area::SqlEditor, "Add or remove a bookmark"),
            (Area::Explorer, "Bookmark the object"),
        ],
        "",
    ),
    command(
        "ToggleMnemonicBookmark",
        &[(Area::SqlEditor, "Bookmark with a digit or letter")],
        "",
    ),
    command("ShowBookmarks", &[(Area::MainWindow, "Show bookmarks")], ""),
    command("GoToFile", &[(Area::MainWindow, "Go to file")], ""),
    command(
        "GoToSymbol",
        &[(Area::MainWindow, "Go to symbol in the workspace's files")],
        "",
    ),
    command("FindAction", &[(Area::MainWindow, "Find action")], ""),
    command(
        "SearchEverywhere",
        &[(Area::MainWindow, "Search everywhere")],
        "",
    ),
    command(
        "SearchSources",
        &[(
            Area::MainWindow,
            "Search in view, routine and trigger sources",
        )],
        "",
    ),
    command("NavigateBack", &[(Area::MainWindow, "Back")], ""),
    command("NavigateForward", &[(Area::MainWindow, "Forward")], ""),
    command("PaletteUp", &[(Area::Search, "Previous result")], ""),
    command("PaletteDown", &[(Area::Search, "Next result")], ""),
    command("PaletteNextTab", &[(Area::Search, "Next tab")], ""),
    command("PalettePreviousTab", &[(Area::Search, "Previous tab")], ""),
    command("SidebarUp", &[(Area::Explorer, "Previous item")], ""),
    command("SidebarDown", &[(Area::Explorer, "Next item")], ""),
    command(
        "SidebarLeft",
        &[(Area::Explorer, "Collapse / go to parent")],
        "",
    ),
    command("SidebarRight", &[(Area::Explorer, "Expand")], ""),
    command(
        "SidebarActivate",
        &[(Area::Explorer, "Open the selected item")],
        "",
    ),
    command(
        "ShowDocumentation",
        &[
            (Area::Explorer, "Quick documentation"),
            (Area::SqlEditor, "Quick documentation for the name"),
        ],
        "",
    ),
    command(
        "FindUsages",
        &[(Area::Explorer, "Find usages and rename")],
        "",
    ),
    command(
        "PreviousProblem",
        &[(Area::Problems, "Previous problem")],
        "",
    ),
    command("NextProblem", &[(Area::Problems, "Next problem")], ""),
    command(
        "OpenProblem",
        &[(Area::Problems, "Open the file of the problem")],
        "",
    ),
    command(
        "GoToReferencedRow",
        &[(
            Area::DataGrid,
            "Go to the row a foreign-key cell references",
        )],
        "",
    ),
    command("CopySelection", &[(Area::DataGrid, "Copy selection")], ""),
    command(
        "CopyWithHeaders",
        &[(Area::DataGrid, "Copy selection with headers")],
        "",
    ),
    command("ExtendUp", &[(Area::DataGrid, "Extend selection up")], ""),
    command(
        "ExtendDown",
        &[(Area::DataGrid, "Extend selection down")],
        "",
    ),
    command(
        "ExtendLeft",
        &[(Area::DataGrid, "Extend selection left")],
        "",
    ),
    command(
        "ExtendRight",
        &[(Area::DataGrid, "Extend selection right")],
        "",
    ),
    command("EditCell", &[(Area::DataGrid, "Edit the cell")], ""),
    command(
        "OpenCellEditor",
        &[(Area::DataGrid, "Edit the cell in the value editor")],
        "",
    ),
    command("SetNull", &[(Area::DataGrid, "Set the cell to NULL")], ""),
    command("DeleteRow", &[(Area::DataGrid, "Delete the row")], ""),
    command("InsertRow", &[(Area::DataGrid, "Insert a row")], ""),
    command(
        "FillDown",
        &[(
            Area::DataGrid,
            "Fill down: copy the top row of the selection into the rows below",
        )],
        "",
    ),
    command(
        "PasteCells",
        &[(Area::DataGrid, "Paste into the selected cells")],
        "",
    ),
    command(
        "PasteAsNewRows",
        &[(Area::DataGrid, "Paste as new rows")],
        "",
    ),
    command(
        "FindInGrid",
        &[(Area::DataGrid, "Find in the loaded rows")],
        "",
    ),
    command("FindNext", &[(Area::DataGrid, "Next match")], ""),
    command(
        "FindPrevious",
        &[
            (Area::DataGrid, "Previous match"),
            (Area::FindBar, "Previous match"),
        ],
        "",
    ),
    command("CloseFind", &[(Area::FindBar, "Close the find bar")], ""),
    command(
        "NextDifference",
        &[(Area::Comparison, "Next difference")],
        "",
    ),
    command(
        "PreviousDifference",
        &[(Area::Comparison, "Previous difference")],
        "",
    ),
    command(
        "ApplyChanges",
        &[(Area::DataGrid, "Review and apply changes")],
        "",
    ),
    command(
        "ToggleBool",
        &[(Area::DataGrid, "Cycle a boolean: true, false, NULL")],
        "",
    ),
    command("ExportData", &[(Area::DataGrid, "Export the table")], ""),
    command(
        "CancelCellEdit",
        &[(Area::CellEditor, "Cancel the edit")],
        "",
    ),
    command(
        "CommitAndNext",
        &[(Area::CellEditor, "Commit and edit the next cell")],
        "",
    ),
    command(
        "CommitAndPrevious",
        &[(Area::CellEditor, "Commit and edit the previous cell")],
        "",
    ),
    command(
        "RevertFilter",
        &[(Area::FilterBar, "Revert to the applied filter")],
        "",
    ),
    command(
        "RunStatement",
        &[(Area::SqlEditor, "Run the statement under the cursor")],
        "",
    ),
    command(
        "RunInnerQuery",
        &[(
            Area::SqlEditor,
            "Run the subquery or WITH query under the cursor on its own",
        )],
        "",
    ),
    command("RunAll", &[(Area::SqlEditor, "Run the whole script")], ""),
    command(
        "DryRun",
        &[(
            Area::SqlEditor,
            "Run in a transaction and roll it back (dry run)",
        )],
        "",
    ),
    command(
        "Explain",
        &[(
            Area::SqlEditor,
            "Show the query plan of the statement without running it",
        )],
        "",
    ),
    command(
        "ExplainAnalyze",
        &[(
            Area::SqlEditor,
            "Run the statement and show the plan with real timings (writes are rolled back)",
        )],
        "",
    ),
    command(
        "FormatSql",
        &[(Area::SqlEditor, "Format the selection, or the whole script")],
        "",
    ),
    command(
        "ExtendSelection",
        &[(
            Area::SqlEditor,
            "Extend the selection to the enclosing clause or statement",
        )],
        "",
    ),
    command(
        "ShrinkSelection",
        &[(Area::SqlEditor, "Shrink the selection again")],
        "",
    ),
    command(
        "ToggleLineComment",
        &[(Area::SqlEditor, "Comment or uncomment the lines")],
        "",
    ),
    command(
        "ToggleBlockComment",
        &[(
            Area::SqlEditor,
            "Wrap the selection in a block comment, or unwrap it",
        )],
        "",
    ),
    command(
        "DuplicateLine",
        &[(Area::SqlEditor, "Duplicate the line or selection")],
        "",
    ),
    command(
        "MoveStatementUp",
        &[(Area::SqlEditor, "Move the statement up")],
        "",
    ),
    command(
        "MoveStatementDown",
        &[(Area::SqlEditor, "Move the statement down")],
        "",
    ),
    command("JoinLines", &[(Area::SqlEditor, "Join lines")], ""),
    command(
        "ToggleCase",
        &[(
            Area::SqlEditor,
            "Toggle upper and lower case of the selection",
        )],
        "",
    ),
    command(
        "ToUpperCase",
        &[(Area::SqlEditor, "Upper-case the selection or word")],
        "",
    ),
    command(
        "ToLowerCase",
        &[(Area::SqlEditor, "Lower-case the selection or word")],
        "",
    ),
    command(
        "GoToDeclaration",
        &[(Area::SqlEditor, "Go to the declaration of the name")],
        "",
    ),
    fixed(
        "ExpandTemplate",
        &[(Area::SqlEditor, "Expand the template before the caret")],
        "Tab after an abbreviation",
    ),
    command(
        "FoldAll",
        &[(Area::SqlEditor, "Fold all statements and subqueries")],
        "",
    ),
    command("UnfoldAll", &[(Area::SqlEditor, "Unfold everything")], ""),
    command(
        "TriggerCompletion",
        &[(Area::SqlEditor, "Show completions")],
        "",
    ),
    command(
        "CancelQuery",
        &[(Area::SqlEditor, "Cancel the running query")],
        "",
    ),
    command(
        "ShowCodeActions",
        &[(Area::SqlEditor, "Show quick fixes and code actions")],
        "",
    ),
    command(
        "CommitTransaction",
        &[(Area::SqlEditor, "Commit the open transaction")],
        "",
    ),
    command(
        "ToggleQueryHistory",
        &[(Area::SqlEditor, "Show or hide the query history")],
        "",
    ),
    command(
        "ShowProblems",
        &[(Area::MainWindow, "Show the problems of the DDL folder")],
        "status bar of a DDL folder",
    ),
    command(
        "CompareWithHead",
        &[(Area::SqlEditor, "Compare the file with the last commit")],
        "compare button of the editor toolbar",
    ),
    command(
        "ShowFileHistory",
        &[(Area::SqlEditor, "Show the Git history of the file")],
        "clock button of the editor toolbar and the Files window's context menu",
    ),
    command(
        "NewFolder",
        &[(Area::Connections, "New folder")],
        "button and folder context menu in the connection list",
    ),
    command(
        "RenameFolder",
        &[(Area::Connections, "Rename the folder")],
        "folder context menu in the connection list",
    ),
    command(
        "DeleteFolder",
        &[(Area::Connections, "Delete the folder")],
        "folder context menu in the connection list",
    ),
    command(
        "CycleFolderColor",
        &[(Area::Connections, "Next folder colour")],
        "folder context menu in the connection list",
    ),
    command(
        "MoveToFolder",
        &[(Area::Connections, "Move the connection to a folder")],
        "connection context menu in the connection list",
    ),
    command(
        "TestConnection",
        &[(Area::Connections, "Test the connection in the form")],
        "button in the connection form",
    ),
    command(
        "BackToConnections",
        &[(Area::MainWindow, "Back to the connections")],
        "button; Disconnect has the shortcut",
    ),
    command(
        "RollbackTransaction",
        &[(Area::SqlEditor, "Roll back the open transaction")],
        "toolbar button in the query tab",
    ),
    command(
        "SetDefault",
        &[(Area::DataGrid, "Set the cell to its default")],
        "cell context menu",
    ),
    command(
        "CloneRow",
        &[(Area::DataGrid, "Clone the row")],
        "cell context menu",
    ),
    command(
        "SetSelectionValue",
        &[(Area::DataGrid, "Set all selected cells to one value")],
        "cell context menu",
    ),
    command(
        "ToggleAutoSubmit",
        &[(Area::DataGrid, "Turn applying edits at once on or off")],
        "toolbar toggle in the data tab",
    ),
    command(
        "RevertCell",
        &[(Area::DataGrid, "Revert the cell")],
        "cell context menu",
    ),
    command(
        "RevertRow",
        &[(Area::DataGrid, "Revert the row")],
        "cell context menu",
    ),
    command(
        "DiscardChanges",
        &[(Area::DataGrid, "Discard all pending changes")],
        "toolbar button",
    ),
    command(
        "CommitCellEdit",
        &[(Area::CellEditor, "Commit the edit")],
        "Enter inside the cell editor",
    ),
    command(
        "CopyAsCsv",
        &[(Area::DataGrid, "Copy as CSV")],
        "grid context menu",
    ),
    command(
        "CopyAsMarkdown",
        &[(Area::DataGrid, "Copy as Markdown")],
        "grid context menu",
    ),
    command(
        "CopyAsSqlInsert",
        &[(Area::DataGrid, "Copy as SQL INSERT")],
        "grid context menu",
    ),
    command(
        "CopyAsSqlUpdate",
        &[(Area::DataGrid, "Copy as SQL UPDATE")],
        "grid context menu",
    ),
    command(
        "CopyAsSqlWhere",
        &[(Area::DataGrid, "Copy as SQL WHERE")],
        "grid context menu",
    ),
    command(
        "CopyAsJsonLines",
        &[(Area::DataGrid, "Copy as JSON Lines")],
        "grid context menu",
    ),
    command(
        "CopyAsXml",
        &[(Area::DataGrid, "Copy as XML")],
        "grid context menu",
    ),
    command(
        "CopyAsHtml",
        &[(Area::DataGrid, "Copy as HTML")],
        "grid context menu",
    ),
    command(
        "CopyAsSqlUpsert",
        &[(Area::DataGrid, "Copy as SQL upsert")],
        "grid context menu",
    ),
    command(
        "ChooseColumns",
        &[(Area::DataGrid, "Choose the columns")],
        "grid context menu and the data tab toolbar",
    ),
    command(
        "FormatColumn",
        &[(Area::DataGrid, "Format the column")],
        "grid context menu",
    ),
    command(
        "FreezeColumns",
        &[(Area::DataGrid, "Freeze columns up to this one")],
        "grid context menu",
    ),
    command(
        "UnfreezeColumns",
        &[(Area::DataGrid, "Unfreeze the columns")],
        "grid context menu",
    ),
    command(
        "HideColumn",
        &[(Area::DataGrid, "Hide the column")],
        "grid context menu",
    ),
    command(
        "CopyAsJson",
        &[(Area::DataGrid, "Copy as JSON")],
        "grid context menu",
    ),
    command(
        "CopyAsSqlIn",
        &[(Area::DataGrid, "Copy as SQL IN list")],
        "grid context menu",
    ),
    command(
        "FilterEqual",
        &[(Area::DataGrid, "Filter: equal to the cell")],
        "grid context menu",
    ),
    command(
        "FilterNotEqual",
        &[(Area::DataGrid, "Filter: not equal to the cell")],
        "grid context menu",
    ),
    command(
        "FilterLess",
        &[(Area::DataGrid, "Filter: less than the cell")],
        "grid context menu",
    ),
    command(
        "FilterGreater",
        &[(Area::DataGrid, "Filter: greater than the cell")],
        "grid context menu",
    ),
    command(
        "FilterStartsWith",
        &[(Area::DataGrid, "Filter: starts with the cell")],
        "grid context menu",
    ),
    command(
        "FilterIsNull",
        &[(Area::DataGrid, "Filter: is NULL")],
        "grid context menu",
    ),
    command(
        "FilterIsNotNull",
        &[(Area::DataGrid, "Filter: is not NULL")],
        "grid context menu",
    ),
    command(
        "FilterInSelection",
        &[(Area::DataGrid, "Filter: one of the selected values")],
        "grid context menu",
    ),
    command(
        "ClearValueFilters",
        &[(Area::DataGrid, "Clear the filters on values")],
        "grid context menu",
    ),
    command(
        "FilterColumn",
        &[(Area::DataGrid, "Quick filter on the column")],
        "grid context menu",
    ),
    command(
        "ShowReferencingRows",
        &[(Area::DataGrid, "Show the rows that reference this one")],
        "grid context menu",
    ),
    command(
        "InspectCell",
        &[(Area::DataGrid, "Inspect the cell")],
        "grid context menu",
    ),
    command(
        "ToggleHiddenColumns",
        &[(Area::DataGrid, "Show or hide the hidden columns")],
        "status bar button",
    ),
    command(
        "CountExact",
        &[(Area::DataGrid, "Count the rows exactly")],
        "status bar button",
    ),
    command(
        "CancelLoad",
        &[(Area::DataGrid, "Stop loading")],
        "status bar button",
    ),
    command(
        "OpenData",
        &[(Area::Explorer, "Open the data")],
        "tree context menu",
    ),
    command(
        "OpenStructure",
        &[(Area::Explorer, "Open the structure")],
        "tree context menu",
    ),
    command(
        "CopyName",
        &[(Area::Explorer, "Copy the name")],
        "tree context menu",
    ),
    command(
        "CopyQualifiedName",
        &[(Area::Explorer, "Copy the name with its schema")],
        "tree context menu",
    ),
    command(
        "NewSelectQuery",
        &[(Area::Explorer, "SELECT * in a new query tab")],
        "tree context menu",
    ),
    command(
        "ExportRelation",
        &[(Area::Explorer, "Export the table")],
        "tree context menu",
    ),
    command(
        "ExportSchemaTables",
        &[(Area::Explorer, "Export the tables of the schema")],
        "tree context menu (schema)",
    ),
    command(
        "ImportIntoTable",
        &[(Area::Explorer, "Import into the table")],
        "tree context menu (table)",
    ),
    command(
        "ImportIntoNewTable",
        &[(Area::Explorer, "Import into a new table")],
        "tree context menu (schema)",
    ),
    command(
        "CopyRelationTo",
        &[(Area::Explorer, "Copy the table to another place")],
        "tree context menu (table) and dragging a table onto a schema",
    ),
    command(
        "CopySchemaTablesTo",
        &[(
            Area::Explorer,
            "Copy the tables of the schema to another place",
        )],
        "tree context menu (schema)",
    ),
    command(
        "DumpDatabase",
        &[(Area::Explorer, "Dump the database")],
        "tree context menu (database)",
    ),
    command(
        "DumpSchema",
        &[(Area::Explorer, "Dump the schema")],
        "tree context menu (schema)",
    ),
    command(
        "RestoreDatabase",
        &[(Area::Explorer, "Restore into the database")],
        "tree context menu (database)",
    ),
    command(
        "RunSqlScript",
        &[(Area::Explorer, "Run an SQL script")],
        "tree context menu (database)",
    ),
    command(
        "SearchData",
        &[(Area::Explorer, "Search in the data")],
        "tree context menu (database, schema)",
    ),
    command(
        "GenerateTestData",
        &[(Area::Explorer, "Generate test data")],
        "tree context menu (table)",
    ),
    command(
        "RunMaintenance",
        &[(Area::Explorer, "Run maintenance")],
        "tree context menu (table)",
    ),
    command(
        "EditGrants",
        &[(Area::Explorer, "Edit the grants")],
        "tree context menu (table, schema)",
    ),
    command(
        "RunCockroachJob",
        &[(Area::Explorer, "Run a CockroachDB job")],
        "tree context menu (table)",
    ),
    command(
        "EditTemplates",
        &[(Area::MainWindow, "Edit the export templates")],
        "grid context menu and Export dialog",
    ),
    command(
        "ShowSource",
        &[(Area::Explorer, "Show the source")],
        "tree context menu",
    ),
    command(
        "CopyDdl",
        &[(Area::Explorer, "Copy the DDL")],
        "tree context menu",
    ),
    command(
        "ToggleFavorite",
        &[(Area::Explorer, "Add to or remove from the favourites")],
        "tree context menu",
    ),
    command(
        "ShowDependencies",
        &[(Area::Explorer, "Show the dependencies")],
        "tree context menu",
    ),
    command(
        "EditComment",
        &[(Area::Explorer, "Edit the comment")],
        "tree context menu",
    ),
    command(
        "DropObject",
        &[(Area::Explorer, "Drop the object")],
        "tree context menu",
    ),
    command(
        "NewTable",
        &[(Area::Explorer, "New table")],
        "tree context menu (schema)",
    ),
    command(
        "ModifyTable",
        &[(Area::Explorer, "Modify the table")],
        "tree context menu (table)",
    ),
    command(
        "GenerateSql",
        &[(Area::Explorer, "Generate SQL")],
        "tree context menu (schema, object)",
    ),
    command(
        "CompareSchema",
        &[(Area::Explorer, "Compare the schema")],
        "tree context menu (schema)",
    ),
    command(
        "ShowDiagram",
        &[(Area::Explorer, "Show a diagram")],
        "tree context menu (schema, table)",
    ),
    command(
        "SaveSnapshot",
        &[(Area::Explorer, "Save a snapshot of the schema")],
        "tree context menu (schema)",
    ),
    command(
        "EditVirtualKeys",
        &[(Area::Explorer, "Edit virtual keys and columns")],
        "tree context menu (table)",
    ),
    command(
        "EditSource",
        &[(Area::Explorer, "Edit the source")],
        "tree context menu (function, trigger, rule)",
    ),
    command(
        "NewFunction",
        &[(Area::Explorer, "New function")],
        "tree context menu (schema)",
    ),
    command(
        "NewProcedure",
        &[(Area::Explorer, "New procedure")],
        "tree context menu (schema)",
    ),
    command(
        "NewTrigger",
        &[(Area::Explorer, "New trigger")],
        "tree context menu (table)",
    ),
    command(
        "NewRule",
        &[(Area::Explorer, "New rule")],
        "tree context menu (table)",
    ),
    command(
        "NewView",
        &[(Area::Explorer, "New view")],
        "tree context menu (schema)",
    ),
    command(
        "NewMaterializedView",
        &[(Area::Explorer, "New materialized view")],
        "tree context menu (schema)",
    ),
    command(
        "NewIndex",
        &[(Area::Explorer, "New index")],
        "tree context menu (table)",
    ),
    command(
        "NewSequence",
        &[(Area::Explorer, "New sequence")],
        "tree context menu (schema)",
    ),
    command(
        "NewEnum",
        &[(Area::Explorer, "New enum type")],
        "tree context menu (schema)",
    ),
    command(
        "NewComposite",
        &[(Area::Explorer, "New composite type")],
        "tree context menu (schema)",
    ),
    command(
        "NewDomain",
        &[(Area::Explorer, "New domain")],
        "tree context menu (schema)",
    ),
    command(
        "NewSchema",
        &[(Area::Explorer, "New schema")],
        "tree context menu (database)",
    ),
    command(
        "NewExtension",
        &[(Area::Explorer, "New extension")],
        "tree context menu (database)",
    ),
    command(
        "ManageRoles",
        &[(Area::Explorer, "Manage the roles")],
        "tree context menu (database)",
    ),
    command(
        "ModifyObject",
        &[(Area::Explorer, "Modify the object")],
        "tree context menu",
    ),
    command(
        "OpenInfo",
        &[(Area::Explorer, "Open the info page")],
        "tree context menu",
    ),
    command(
        "ReadSchemaNames",
        &[(Area::Explorer, "Read only the names of the schema")],
        "schema context menu",
    ),
    command(
        "ReadSchemaStructure",
        &[(Area::Explorer, "Read the structure of the schema")],
        "schema context menu",
    ),
    command(
        "ReadSchemaSources",
        &[(
            Area::Explorer,
            "Read the structure and sources of the schema",
        )],
        "schema context menu",
    ),
    command(
        "ResetSchemaLevel",
        &[(Area::Explorer, "Read the schema at the usual level")],
        "schema context menu",
    ),
    command(
        "ShowAbout",
        &[(Area::Everywhere, "About SaveSlot")],
        "settings dialog, Help menu",
    ),
    command(
        "ReportBug",
        &[(Area::Everywhere, "Report a bug")],
        "About dialog, Help menu",
    ),
    command(
        "OpenFolder",
        &[(Area::Everywhere, "Open a folder")],
        "connections toolbar, File menu",
    ),
    command(
        "CloseWorkspace",
        &[(Area::Everywhere, "Close the folder")],
        "connections toolbar, File menu",
    ),
    command("Undo", &[(Area::Text, "Undo")], ""),
    command("Redo", &[(Area::Text, "Redo")], ""),
    command("Cut", &[(Area::Text, "Cut")], ""),
    command("Copy", &[(Area::Text, "Copy")], ""),
    command("Paste", &[(Area::Text, "Paste")], ""),
    command("SelectAll", &[(Area::Text, "Select all")], ""),
    command("FindInText", &[(Area::Text, "Find")], ""),
    command("ReplaceInText", &[(Area::Text, "Replace")], ""),
    command("IndentLines", &[(Area::Text, "Indent")], ""),
    command("OutdentLines", &[(Area::Text, "Outdent")], ""),
    command("AddCursorAbove", &[(Area::Text, "Add a cursor above")], ""),
    command("AddCursorBelow", &[(Area::Text, "Add a cursor below")], ""),
    command(
        "DeleteToLineStart",
        &[(Area::Text, "Delete to the start of the line")],
        "",
    ),
    command(
        "DeleteToLineEnd",
        &[(Area::Text, "Delete to the end of the line")],
        "",
    ),
    command(
        "DeletePreviousWord",
        &[(Area::Text, "Delete the word before")],
        "",
    ),
    command(
        "DeleteNextWord",
        &[(Area::Text, "Delete the word after")],
        "",
    ),
    command(
        "MoveToLineStart",
        &[(Area::Text, "Go to the start of the line")],
        "",
    ),
    command(
        "MoveToLineEnd",
        &[(Area::Text, "Go to the end of the line")],
        "",
    ),
    command(
        "MoveToTextStart",
        &[(Area::Text, "Go to the start of the text")],
        "",
    ),
    command(
        "MoveToTextEnd",
        &[(Area::Text, "Go to the end of the text")],
        "",
    ),
    command(
        "MoveToPreviousWord",
        &[(Area::Text, "Go to the word before")],
        "",
    ),
    command(
        "MoveToNextWord",
        &[(Area::Text, "Go to the word after")],
        "",
    ),
    command(
        "SelectToLineStart",
        &[(Area::Text, "Select to the start of the line")],
        "",
    ),
    command(
        "SelectToLineEnd",
        &[(Area::Text, "Select to the end of the line")],
        "",
    ),
    command(
        "SelectToTextStart",
        &[(Area::Text, "Select to the start of the text")],
        "",
    ),
    command(
        "SelectToTextEnd",
        &[(Area::Text, "Select to the end of the text")],
        "",
    ),
    command(
        "SelectToPreviousWord",
        &[(Area::Text, "Select to the word before")],
        "",
    ),
    command(
        "SelectToNextWord",
        &[(Area::Text, "Select to the word after")],
        "",
    ),
];

/// Names of actions that were renamed, with the name they have now. Shortcuts saved under the old
/// one keep working, so an entry is never removed.
const ALIASES: &[(&str, &str)] = &[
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

/// Pairs that share a key on purpose: the command of an outer area, and that of an inner one that
/// takes the key while the inner area has the focus.
const MEANT: &[(&str, &str)] = &[
    // Escape leaves what is open inside before it cancels a query.
    ("CancelQuery", "CancelCellEdit"),
    ("CancelQuery", "CloseFind"),
    ("CancelQuery", "RevertFilter"),
    // Text in a cell or a filter is copied, pasted and deleted as text.
    ("CopySelection", "Copy"),
    ("PasteCells", "Paste"),
    ("DeleteRow", "DeleteToLineEnd"),
    ("DeleteRow", "DeleteNextWord"),
    // The same idea, for what has the focus.
    ("FocusSidebarFilter", "FindInGrid"),
    ("FocusSidebarFilter", "FindInText"),
    ("FindInGrid", "FindInText"),
    ("SaveFile", "ApplyChanges"),
    ("GoToDeclaration", "GoToReferencedRow"),
    ("DuplicateLine", "FillDown"),
    // The grid's keys, while the grid has the focus.
    ("GoToFile", "SetNull"),
    ("OpenCellEditor", "FindPrevious"),
    // Ctrl+Q quits on Windows and Linux, but shows the documentation of a name (as in DataGrip).
    ("Quit", "ShowDocumentation"),
];

/// Commands of text fields, with the action of the UI library each stands for. They have names of
/// our own, so an update of the library cannot break a keymap file.
pub const TEXT_COMMANDS: &[(&str, &str)] = &[
    ("Undo", "input::Undo"),
    ("Redo", "input::Redo"),
    ("Cut", "input::Cut"),
    ("Copy", "input::Copy"),
    ("Paste", "input::Paste"),
    ("SelectAll", "input::SelectAll"),
    ("FindInText", "input::Search"),
    ("ReplaceInText", "input::Replace"),
    ("IndentLines", "input::Indent"),
    ("OutdentLines", "input::Outdent"),
    ("AddCursorAbove", "input::AddCursorAbove"),
    ("AddCursorBelow", "input::AddCursorBelow"),
    ("DeleteToLineStart", "input::DeleteToBeginningOfLine"),
    ("DeleteToLineEnd", "input::DeleteToEndOfLine"),
    ("DeletePreviousWord", "input::DeleteToPreviousWordStart"),
    ("DeleteNextWord", "input::DeleteToNextWordEnd"),
    ("MoveToLineStart", "input::MoveHome"),
    ("MoveToLineEnd", "input::MoveEnd"),
    ("MoveToTextStart", "input::MoveToStart"),
    ("MoveToTextEnd", "input::MoveToEnd"),
    ("MoveToPreviousWord", "input::MoveToPreviousWord"),
    ("MoveToNextWord", "input::MoveToNextWord"),
    ("SelectToLineStart", "input::SelectToStartOfLine"),
    ("SelectToLineEnd", "input::SelectToEndOfLine"),
    ("SelectToTextStart", "input::SelectToStart"),
    ("SelectToTextEnd", "input::SelectToEnd"),
    ("SelectToPreviousWord", "input::SelectToPreviousWordStart"),
    ("SelectToNextWord", "input::SelectToNextWordEnd"),
];

/// Actions that carry data (a template name), so they come only from menus that fill it in: they
/// are neither in the catalogue nor listed in Find action.
#[cfg(test)]
pub const DATA_ACTIONS: &[&str] = &["CopyAsTemplate"];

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
