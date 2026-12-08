# User-visible text of the windows added in Phase 9. Keys are `<area>-<thing>`; `{ $name }` marks values.

tasks-title = Background tasks
tasks-empty = No background tasks yet.
tasks-waiting = Waiting for a free slot
tasks-running = Running
tasks-running-percent = Running, { $percent }%
tasks-done = Done
tasks-cancelled = Cancelled
tasks-failed = Failed: { $message }
tasks-cancel = Cancel
tasks-show-in-folder = Show in folder
tasks-clear-finished = Clear finished
tasks-close = Close
tasks-about-left = about { $time } left
tasks-status-bar = { $count ->
    [one] 1 background task
   *[other] { $count } background tasks
}
tasks-status-bar-idle = Background tasks
tasks-quit-title = Background tasks are running
tasks-quit-more = …and { $count } more
tasks-quit-description = They will be cancelled and partial files removed if you quit now.
tasks-quit-ok = Cancel all and quit
tasks-quit-keep = Keep running

services-title = Services
services-lost = The connection was lost.
services-reconnect = Reconnect
services-reconnecting = Reconnecting…
services-schema-browser = Schema browser
services-state-idle = Idle
services-state-busy = Busy
services-state-broken = Broken
services-state-in-transaction = In transaction
services-state-failed-transaction = Transaction failed
services-shared-by = { $state } · shared by { $count } tabs
services-attach = Attach { $tab }
services-detach = Detach { $tab }
services-cannot-attach = Cannot attach
services-sessions = { $count ->
    [one] 1 session
   *[other] { $count } sessions
}
console-shared-session = Shared session

settings-title = Settings
settings-search = Search settings
settings-modified-only = Modified only
settings-reset = Reset
settings-save = Save
settings-cancel = Cancel
settings-nothing-found = No setting matches.
settings-cat-general = General
settings-cat-editor = Editor
settings-cat-data = Data
settings-cat-connections = Connections
settings-cat-history = History
settings-cat-advanced = Advanced

connections-title = Connections
connections-search = Search connections
connections-new = New connection
connections-new-folder = New folder
connections-connect = Connect
connections-connect-tip = Connect to the selected connection
connections-connecting = Connecting to { $name }…
connections-cancel = Cancel
connections-details = Details
connections-hide-details = Hide details
connections-read-only = Read-only
connections-empty-title = No connections yet
connections-empty-body = Add a PostgreSQL, CockroachDB or SQLite connection. You can paste a postgresql:// URL into the form.
connections-no-match-title = No matching connections
connections-no-match-body = Nothing is called or points at “{ $query }”.
connections-new-subfolder = New subfolder…
connections-rename-folder = Rename or move…
connections-folder-colour = Change colour
connections-delete-folder = Delete folder
connections-edit = Edit…
connections-duplicate = Duplicate
connections-move = Move to folder…
connections-delete = Delete…
loading-table = Opening table…
loading-structure = Reading the table definition…
loading-source = Reading the source…
loading-jobs = Reading the jobs…
loading-sizes = Reading the sizes…
connections-edit-button = Edit
connections-delete-button = Delete
connections-next = Next connection
connections-never-connected = Never connected
connections-just-now = Just now
connections-minutes-ago = { $n } min ago
connections-hours-ago = { $n } h ago
connections-days-ago = { $n ->
    [one] Yesterday
   *[other] { $n } days ago
}
connections-field-host = Host
connections-field-port = Port
connections-field-database = Database
connections-field-user = User
connections-field-sign-in = Sign-in
connections-field-tls = TLS
connections-field-route = Route
connections-field-folder = Folder
connections-field-file = File
connections-field-last-connected = Last connected
connections-sign-in-password = Password
connections-sign-in-cert = Client certificate
connections-sign-in-none = No password

app-shortcuts = Keyboard shortcuts
app-settings = Settings
app-light-mode = Switch to light mode
app-dark-mode = Switch to dark mode
workspace-read-only = Read-only
workspace-search-everywhere = Search everywhere
workspace-go-to-object = Go to table or view
workspace-new-query = New query console
workspace-disconnect = Disconnect
workspace-close-tab = Close tab
workspace-tab-modified = Unsaved changes or an open transaction
workspace-empty-title = Nothing open yet
workspace-empty-body = Open a table or view from the explorer on the left, or start a query console.
workspace-connection-lost = Connection lost

query-run = Run
query-run-tip = Run the statement at the caret (or the selection)
query-run-all = Run the whole script
query-cancel = Cancel the running statement
query-schema = Schema
query-transaction-tip = Transaction mode and isolation level
query-transaction-mode = Transaction mode
query-isolation = Isolation level (next transaction)
query-commit = Commit
query-rollback = Roll back
query-savepoint = Create a savepoint
query-rollback-to = Roll back to a savepoint
query-tx-open = { $count ->
    [one] Transaction open { $time } · 1 statement
   *[other] Transaction open { $time } · { $count } statements
}
query-cancelling = Cancelling…
query-progress = Statement { $current } of { $total } · { $seconds } s
query-options = Run options
query-max-rows = Rows to fetch
query-stop-on-error = Stop on error
query-hints = Show hints under the editor
query-format = Format SQL
query-history = Query history
query-output = Output
query-problems = Problems
query-structure = Structure
query-pin = Pin this result (keep it on the next run)
query-unpin = Unpin this result
query-rename = Rename this result
query-close-others = Close the other results
query-close-result = Close this result
query-clear-output = Clear the output
query-rows = { $count ->
    [one] 1 row
   *[other] { $shown } rows
}
query-millis = { $ms } ms
query-truncated = More rows exist: raise the row limit in Run options and run again
query-copy-csv = Copy as CSV
query-copy-json = Copy as JSON
query-export = Export…
query-no-rows = The statement returned no rows.

table-data = Data
table-structure = Structure
table-ddl = DDL
table-info = Info

data-recent-filters = Recent filters
data-apply-filter = Apply
data-refresh = Reload rows
data-export = Export…
data-read-only = Read-only: { $reason }
data-add-row = Add a row
data-delete-row = Delete the selected rows
data-pending = { $count ->
    [one] 1 pending change
   *[other] { $count } pending changes
}
data-discard = Discard
data-review-apply = Review & apply
data-apply-failed = Last apply failed: { $message }
data-showing = showing { $range }
data-cancel-load = Cancel
data-hide-hidden = Hide hidden columns
data-show-hidden = Show hidden columns
data-count-exact = Count rows exactly
sidebar-rls-tip = Row-level security is on: queries see only the rows its policies allow.
data-empty-title = No rows yet
data-empty-body = This table is empty.
data-empty-body-editable = This table is empty. Add a row here; nothing is written until you review and apply.
data-no-match-title = No rows match the filter
data-no-match-body = Nothing matches WHERE { $filter }.
data-clear-filter = Clear filter
data-retry-describe = Retry
data-open-cell-editor = Open the full editor (Shift+Enter)
data-editing-cell = Editing { $column } ({ $type }): Enter keeps it, Tab moves on, Esc cancels, Shift+Enter opens the full editor
explorer-refresh = Reload the explorer
query-no-problems = No problems found in this script.
query-no-statements = The script has no statements yet.
query-problem-error = Error
query-problem-warning = Warning
query-problem-at = { $kind } · line { $line }, column { $column }
query-hint-column = Value for column { $name }
