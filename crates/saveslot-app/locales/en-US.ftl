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
tasks-show-log = Log
tasks-hide-log = Hide log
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

source-none = { $name } has no source text: a { $kind } has no definition to show.
status-env-prod-tip = Production connection: changes ask for confirmation before they are applied.
status-env-tip = Environment of { $name }
status-connected = Connected
status-connected-tip = Connected. Click to measure the round trip to the server.
status-latency-tip = Round trip to the server: { $latency }, measured when you connected or last clicked here. Click to measure it again. SaveSlot sends nothing to an idle server on its own.
status-local-file = Local file
status-ddl-folder = DDL folder · { $dialect }
status-disconnected = Disconnected
status-disconnected-tip = The connection to the server was lost. Click to reconnect.
status-reconnecting-tip = Connecting to the server again.
status-user-tip = Signed in as { $user } to the database { $database }.
status-tls-verified = TLS
status-tls-verified-tip = Encrypted, and the server's certificate was verified.
status-tls-unverified = TLS not verified
status-tls-unverified-tip = Encrypted, but the server's certificate was not checked, so the server's identity is not confirmed.
status-tls-off = Not encrypted
status-tls-off-tip = The connection is not encrypted: anyone on the network path can read it.
status-transactions = { $count ->
    [one] Transaction open
   *[other] { $count } transactions open
}
status-transactions-tip = A console has an open transaction: its changes are not visible to others, and it may hold locks, until you commit or roll back. Click to go to it.
status-pending = { $count ->
    [one] 1 unapplied change
   *[other] { $count } unapplied changes
}
status-pending-tip = Edits that are not written to the database yet. Click to go to them.
status-read-only-tip = This connection is read-only: SaveSlot will not write to the database.
status-resources-tip = SaveSlot itself is using { $memory } of memory and { $cpu } of the processor ({ $cores } cores). The database server is not included. Updated every 2 seconds.
status-tasks-tip = Imports, exports, copies and other work running in the background
op-log-tip = How long your last action spent in the database. Click for its steps and the recent ones.
op-log-title = Recent actions
op-log-clear = Clear
op-log-empty = Nothing has run yet.
op-connect = Connect
op-ping = Ping
op-statement = Statement
op-query = Query
op-page-fetch = Page fetch
op-apply-changes = Apply changes
op-schema-change = Schema change
op-schema-load = Schema load
op-stream = Stream
op-load = Load
op-engine-call = Engine call
op-more = and { $count } more steps
op-slowest = ★ slowest
op-steps = { $count ->
    [one] 1 step
   *[other] { $count } steps
}
action-open = Open { $target }
action-scroll = Scroll { $target }
action-sort = Sort { $target }
action-filter = Filter { $target }
action-refresh = Refresh { $target }
action-connect = Connect { $target }
action-reconnect = Reconnect { $target }
action-test-connection = Test connection { $target }
action-load-objects = Load objects of { $target }
action-describe = Describe { $target }
action-apply = Apply changes to { $target }
action-apply-results = Apply changes to results
action-run-statement = Run statement
action-run-script = Run { $count } statements
action-explain = Explain
action-distsql = Get DistSQL link
action-open-editor = Open editor
action-run-change = Run schema change
action-prepare-drop = Prepare drop
action-read-schema = Read schema { $target }
action-snapshot = Save snapshot of { $target }
action-read-source = Read source of { $target }
action-read-sizes = Read sizes of { $target }
action-compare = Compare schemas
action-read-grants = Read grants
action-check-table = Check { $target }
action-list-backups = List backups
action-start-job = Start job
action-compile = Compile
action-prepare-copy = Prepare copy
action-test-connection-plain = Test connection
action-test-data = Generate test data
action-search-data = Search data
action-export = Export
action-import = Import
action-read-columns = Read columns
action-generate = Generate script
action-backup = Back up
action-restore = Restore
action-run-script-file = Run script file
action-run-statements = Run statements
action-diagram = Read diagram of { $target }
action-admin-refresh = Refresh { $target }
action-admin-signal = Signal session
action-count = Count rows of { $target }
action-list-jobs = List jobs
action-list-databases = List databases
step-read-columns = Read columns
step-enum-labels = Read enum labels
step-check-editable = Check editable
step-estimate = Estimate rows
step-describe = Describe table
step-read-ddl = Read DDL
step-rows = Rows { $from }–{ $to }
step-last-rows = Last rows
step-list-databases = List databases
step-load-objects = Load objects
step-statement = Statement { $n } of { $total }
step-rerun = Re-run
action-control-job = Change job

settings-title = Settings
settings-search = Search settings
settings-modified-only = Modified only
settings-reset = Reset to default
settings-save = Save
settings-cancel = Cancel
settings-nothing-found = No setting matches.
theme-file-empty = there are no themes in it
theme-file-nameless = a theme in it has no name
theme-file-unused = Not used: { $file }: { $why }
theme-file-kept = Last good version in use: { $file }: { $why }
theme-file-bad = Theme file has an error
theme-file-bad-kept = { $file }: { $why }. SaveSlot keeps using its last good version.
theme-file-bad-gone = { $file }: { $why }. Its themes are not available.
theme-missing = Theme not found
theme-missing-body = SaveSlot cannot find a { $mode ->
        [dark] dark
       *[light] light
    } theme called “{ $name }” and uses { $default } until it is back.
sql-colors-for = Colours for
sql-colors-dark = Dark themes
sql-colors-light = Light themes
sql-colors-reset-all = Reset all
sql-colors-keyword = Keywords
sql-colors-table = Tables and views
sql-colors-column = Columns
sql-colors-alias = Aliases
sql-colors-function = Functions
sql-colors-string = Strings
sql-colors-number = Numbers
sql-colors-comment = Comments
sql-colors-parameter = Parameters
sql-colors-error = Error underline
sql-colors-of = Colour of { $part }
sql-colors-pick = Pick a colour for { $part }
sql-colors-reset = Reset { $part }
sql-colors-wrong = Write a colour like #4fd1c5.
sql-colors-hard-to-read = Hard to read on this background: { $parts }.
sql-colors-messages-hard-to-read = Error messages are hard to read in the colour of the error underline.
settings-cat-appearance = Appearance
settings-cat-editor = Editor
settings-cat-data = Data
settings-cat-connections = Connections
settings-cat-history = History
settings-cat-keymap = Keymap
settings-cat-tools = External tools
settings-cat-advanced = Advanced

connections-title = Connections
connections-search = Search connections
connections-new = New connection
connections-new-folder = New folder
connections-import = Import…
connections-new-in-folder = New connection in this folder
connections-folder-named = Folder { $name }
connections-folder-count = { $n ->
    [one] 1 connection
   *[other] { $n } connections
}
connections-connect = Connect
connections-connect-tip = Connect to the selected connection
connections-connecting = Connecting to { $name }…
connections-cancel = Cancel
connections-details = Details
connections-hide-details = Hide details
connections-read-only = Read-only
connections-empty-title = No connections yet
connections-empty-body = Add a PostgreSQL, CockroachDB, MySQL, MariaDB, SQLite or DuckDB connection. You can paste its URL into the form.
connections-no-match-title = No matching connections
connections-no-match-body = Nothing is called or points at “{ $query }”.
connections-new-subfolder = New subfolder…
connections-rename-folder = Rename or move…
connections-folder-colour = Change colour
connections-delete-folder = Delete folder
connections-edit = Edit…
connections-duplicate = Duplicate
connections-copy-string = Copy connection string
connections-copy-string-done = Connection string copied. The password is a <password> placeholder.
connections-copy-string-title = Copied
connections-move = Move to folder…
connections-delete = Delete…
loading-table = Opening table…
loading-structure = Reading the table definition…
loading-source = Reading the source…
loading-jobs = Reading the jobs…
loading-sizes = Reading the sizes…
source-load-failed = Could not load the source
data-open-failed = Could not open the table
data-applying = Applying changes…
data-applied = Changes applied
structure-load-failed = Could not read the table definition
jobs-load-failed = Could not list the jobs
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
connections-field-path = Path
connections-field-dialect = Dialect
connections-field-schema = Schema
connections-field-last-connected = Last connected
connections-section-server = Server
connections-section-access = Access
connections-section-file = File
connections-section-activity = Activity
connections-prod-notice = Production connection. SaveSlot asks you to confirm before it applies edits, runs scripts, restores or copies data here.
connections-read-only-notice = Read-only connection. SaveSlot refuses statements that write or change the schema here; reading works as usual.
connections-list-hint-keys = , or press { $keys }
connections-list-hint = Double-click a connection to connect{ $keys }. Drag a connection or folder onto a folder to move it there, or below the list to take it out.
connections-sign-in-password = Password
connections-sign-in-cert = Client certificate
connections-sign-in-none = No password
connections-delete-title = Delete “{ $name }”?
connections-delete-body = { $target } is removed from SaveSlot, together with its saved password. The database itself is not touched. This cannot be undone.
connections-discard-title = Discard your changes?
connections-discard-new-title = Discard this new connection?
connections-discard-body = What you typed in the form is lost.
connections-discard = Discard
connections-keep-editing = Keep editing
connections-env-none = None
connections-env-dev = Dev
connections-env-staging = Staging
connections-env-prod = Prod
connections-form-new-title = New connection
connections-form-duplicate = “{ $name }” already connects to { $target }. Edit that connection, or change the host, port, database, user or file here to make a different one.
connections-form-duplicate-folder = “{ $name }” already reads { $target }. Edit it, or choose another folder or dialect.
connections-form-edit-title = Edit “{ $name }”
connections-form-new-subtitle = Saved on this computer. Passwords go to your system keychain, never to a file.
connections-form-edit-subtitle = Changes apply the next time you connect.
connections-form-type-server = Server
connections-form-type-server-caption = PostgreSQL or CockroachDB
connections-form-type-mysql = MySQL
connections-form-type-mysql-caption = MySQL or MariaDB
connections-form-type-file = SQLite file
connections-form-type-file-caption = A database file on this computer
connections-form-type-duckdb = DuckDB file
connections-form-type-duckdb-caption = A database file on this computer, or one in memory
connections-form-type-ddl-caption = .sql files that describe a database. Nothing runs.
connections-form-ddl-path = Folder
connections-form-ddl-path-placeholder = /path/to/ddl
connections-form-choose = Choose…
connections-form-select-folder = Select folder
connections-form-dialect = Dialect
connections-form-schema = Schema
connections-form-schema-note = For names written without one.
connections-form-read-first = Read first
connections-form-read-first-note = Optional: files or subfolders to read first, one per line. The rest are read in name order.
connections-form-url-placeholder = Paste a postgresql://, mysql:// or mariadb:// URL to fill in the form
connections-form-paste-another = Paste another URL
connections-form-tab-connection = Connection
connections-form-tab-security = Security
connections-form-tab-proxy = Proxy
connections-form-tab-session = Session
connections-form-tab-changed = Changed from the defaults
connections-form-group-sign-in = Sign-in
connections-form-group-organise = Organise
connections-form-group-certificates = Certificates
connections-form-name = Name
connections-form-name-placeholder = Optional: named after the host or file if empty
connections-form-folder = Folder
connections-form-folder-placeholder = None, or e.g. Prod/EU
connections-form-environment = Environment
connections-form-read-only = Read-only: block every write to this database
connections-form-host = Host
connections-form-port = Port
connections-form-database = Database
connections-form-user = User
connections-form-password-from = Password from
connections-form-password = Password
connections-form-password-placeholder = Password
connections-form-password-keep = Leave empty to keep the saved one
connections-form-save-password = Save the password in the keychain
connections-form-no-keychain = No system keychain found: passwords will not be saved, so you are asked when you connect.
connections-form-variable = Variable
connections-form-command = Command
connections-form-variable-note = Read from the environment when you connect.
connections-form-command-note = Run without a shell when you connect (10 s limit). Its output is the password and is never saved or logged.
connections-form-ask-every-time-note = You are asked for the password at every connect. Nothing is stored.
connections-form-ask-once-note = You are asked once; SaveSlot remembers it until you quit.
connections-form-my-cnf-note = Looked up in ~/.my.cnf ([client], [mysql] or [mariadb]) when you connect, if it names this user and host. Options other than the password are not used.
connections-form-socket = Socket file
connections-form-socket-placeholder = /run/mysqld/mysqld.sock
connections-form-socket-note = Optional. A socket is on this computer, so it is used instead of the host, port, TLS and proxy.
connections-form-pgpass-note = Looked up in ~/.pgpass (or PGPASSFILE) when you connect.
connections-form-file = Database file
connections-form-browse = Browse…
connections-form-new-file = New file…
connections-form-open = Open
connections-form-recent = Recent files
connections-form-memory-note = The data is gone when you disconnect.
connections-form-select-file = Select file
connections-form-tls-mode = TLS mode
connections-form-tls-unverified = This mode encrypts but does not check who the server is. Use verify-full for production.
connections-form-tls-off = Traffic to the server is not encrypted.
connections-form-tls-verified = The server's certificate is checked before anything is sent.
connections-form-ca = CA certificate
connections-form-cert = Client certificate
connections-form-key = Client key
connections-form-ca-placeholder = CA certificate (PEM)
connections-form-cert-placeholder = Client certificate (PEM)
connections-form-key-placeholder = Client key (PEM)
connections-form-cert-note = A client certificate without a password signs in with the certificate alone.
connections-form-route = Connect
connections-form-direct-note = SaveSlot connects straight to the server.
connections-form-proxy-address = Proxy address
connections-form-proxy-user = Proxy user
connections-form-proxy-password = Proxy password
connections-form-proxy-password-placeholder = Leave empty to keep the saved one
connections-form-proxy-note = The proxy password is kept in the keychain.
connections-form-optional = Optional
connections-form-statement-timeout = Statement timeout
connections-form-lock-timeout = Lock timeout
connections-form-idle-timeout = Idle-in-transaction timeout
connections-form-keepalive = Keep-alive
connections-form-seconds-note = In seconds. Empty keeps the server's default; 0 turns a timeout off.
connections-form-server-default = Server default
connections-form-off = Off
connections-form-app-suffix = Application name suffix
connections-form-app-suffix-placeholder = Shown in pg_stat_activity
connections-form-extra-settings = Extra settings (name = value, one per line)
connections-form-startup-script = Startup script
connections-form-startup-script-note = Runs once for every new session. If it fails, so does the connection.
connections-form-test = Test connection
connections-form-testing = Testing…
connections-form-save = Save
connections-form-save-new = Save connection

app-shortcuts = Keyboard shortcuts
app-settings = Settings
app-light-mode = Switch to light mode
app-dark-mode = Switch to dark mode
main-window-read-only = Read-only
main-window-search-everywhere = Search everywhere
main-window-go-to-object = Go to table or view
main-window-new-query = New query console
main-window-disconnect = Disconnect
main-window-close-tab = Close tab
main-window-close-named = Close { $name }
main-window-tab-modified = Unsaved changes or an open transaction
main-window-empty-title = Nothing open yet
main-window-empty-body = Open a table or view from the explorer on the left, or start a query console.
main-window-connection-lost = Connection lost

query-run = Run
query-ready = Ready.
query-ready-statement = { $keys } runs the statement under the cursor.
query-ready-all = { $keys } runs everything.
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
query-editor-options = Editor options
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
query-compare = Compare with another result…
compare-title = Compare results
compare-title-of = Compare { $result } with…
compare-with = Compare with
compare-match = Match rows
compare-by-key = By key columns
compare-by-position = By position
compare-no-common-columns = The two results have no column names in common: compare by position.
compare-run = Compare
compare-need-two = Run another query first: there is no other result to compare with.
compare-tab-title = { $left } ↔ { $right }
diff-summary = { $changed } changed, { $added } added, { $removed } removed, { $same } the same
diff-duplicate-keys = { $count ->
    [one] 1 row repeats a key (matched in order)
   *[other] { $count } rows repeat a key (matched in order)
}
diff-position = Difference { $at } of { $total }
diff-no-differences = No differences
diff-previous = Previous difference
diff-next = Next difference
diff-side-by-side = Side by side
diff-unified = Unified
diff-text-summary = { $count ->
    [one] 1 place differs
   *[other] { $count } places differ
}
result-edit-checking = Checking whether these rows can be edited…
result-edit-read-only = Read-only result: { $reason }
result-edit-editable = Editable: changes go to { $table } by its key ({ $key }). Double-click a cell to edit it.
result-edit-pending = { $count ->
    [one] 1 pending change
   *[other] { $count } pending changes
}
result-edit-review = Review and apply…
result-edit-discard = Discard
result-edit-not-select = only the rows of a SELECT can be edited
result-edit-join = the query joins tables, so a result row is not one table row
result-edit-grouped = rows are grouped or made distinct (GROUP BY, HAVING or DISTINCT)
result-edit-set-operation = the query combines results (UNION, INTERSECT or EXCEPT)
result-edit-derived = the rows do not come straight from a table (a subquery, a WITH query, a function or VALUES)
result-edit-origins-unknown = DuckDB does not say which table a result column comes from. Edit the rows in the table's data view.
result-edit-no-table-columns = no column comes from a table
result-edit-several-tables = the columns come from more than one table
result-edit-unknown-table = the table the columns come from could not be found
result-edit-no-identity = { $table } cannot be edited: { $reason }
result-edit-missing-identity = the key columns ({ $columns }) are not all in the result; add them to the SELECT list
result-edit-read-only-connection = this connection is read-only
result-edit-check-failed = could not check the table ({ $error })
result-edit-cannot-edit = Cannot edit this cell
result-edit-nothing = Nothing to apply
result-edit-tx-open-title = Finish the open transaction first
result-edit-tx-open = Applying runs its own transaction. Commit or roll back the console's transaction, then apply.
result-edit-running = Wait for the run to finish, then apply.
result-edit-applied = Changes applied
result-edit-applied-body = { $count ->
    [one] 1 statement ran in one transaction.
   *[other] { $count } statements ran in one transaction.
}
result-edit-rerun-failed = The changes were applied, but running the query again failed: { $error }
result-edit-discard-title = Discard unapplied changes?
result-edit-discard-description = { $count ->
    [one] 1 change in a query result has not been applied. It is lost if you continue.
   *[other] { $count } changes in query results have not been applied. They are lost if you continue.
}
result-edit-discard-ok = Discard and continue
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
data-filter-placeholder = Example: { $example }  ({ $keys })
data-filter-placeholder-plain = WHERE …  ({ $keys })
data-filter-apply = Enter to apply
data-filter-revert = { $keys } to revert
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
data-value-filters = Filtered by value:
data-remove-value-filter = Remove this condition
data-follow-link = { $key }+click to open { $table }
data-showing-approx-tip = You jumped here with the scrollbar, so row numbers are counted from where you landed. Rows added or removed above since then can shift them. Rows are never skipped or repeated.
data-cancel-load = Cancel
data-total = Total
data-total-unknown = unknown
data-total-unknown-tip = This database keeps no row statistics, so the total is known once you reach the last row. Count rows exactly (Σ) to find it now.
data-total-estimate-tip = Estimated from the table statistics, which can be out of date. Count rows exactly (Σ) for the real number.
data-counting = counting…
data-loaded = Loaded
data-of-total = of { $total }
data-loaded-tip = Rows held in memory now. Pages far from where you are looking are dropped and fetched again when you scroll back, so on a big table this stays a window of the table.
data-fetching = Fetching
data-fetching-rows = { $count ->
    [one] 1 row
   *[other] { $rows } rows
}
data-viewing = Viewing
data-last-fetch-tip = How long the last page took to fetch
data-hide-hidden = Hide hidden columns
data-show-hidden = Show hidden columns
data-count-exact = Count rows exactly
sidebar-rls-tip = Row-level security is on: queries see only the rows its policies allow.
sidebar-lock-tip = Rows cannot be edited here: no primary key or non-null unique constraint, or it is a view.
sidebar-retry = Retry
sidebar-filter-placeholder = Filter objects
sidebar-filter-short = Filter
sidebar-view-options = View options
sidebar-show = Show
sidebar-show-all-databases = All databases of the server
sidebar-show-system = System objects
sidebar-show-empty-groups = Empty groups
sidebar-sort = Sort
sidebar-sort-name = By name
sidebar-sort-kind = By kind
sidebar-collapse-all = Collapse all
sidebar-no-matches = No matches
sidebar-no-matches-body = Nothing in the open databases is named like “{ $filter }”.
sidebar-clear-filter = Clear filter
data-empty-title = No rows yet
data-empty-body = This table is empty.
data-empty-body-editable = This table is empty. Add a row here; nothing is written until you review and apply.
data-no-match-title = No rows match the filter
data-no-match-body = Nothing matches WHERE { $filter }.
data-clear-filter = Clear filter
data-retry-describe = Retry
data-open-cell-editor = Open the full editor
data-editing-cell = Editing { $column } ({ $type }): { $keys }
data-editing-keep = Enter keeps it
data-editing-next = { $keys } moves on
data-editing-cancel = { $keys } cancels
data-editing-open = { $keys } opens the full editor
explorer-refresh = Reload the explorer
query-no-problems = No problems found in this script.
query-no-statements = The script has no statements yet.
query-problem-error = Error
query-problem-warning = Warning
query-problem-weak-warning = Weak warning
query-problem-group = { $code } · { $count }
query-problem-at = { $kind } · line { $line }, column { $column }
query-hint-column = Value for column { $name }
agg-count = Count
agg-non-null = Non-null
agg-distinct = Distinct
agg-sum = Sum
agg-avg = Avg
agg-median = Median
agg-min = Min
agg-max = Max
agg-computing = Computing aggregates over { $cells } cells…
agg-unloaded = Row { $row } of the selection is not loaded yet; scroll to it for aggregates.
view-grid = Grid
view-transposed = Transposed
view-record = Record
view-text = Text
view-tree = Tree
view-row = Row { $n }
view-record-prev = Previous row
view-record-next = Next row
view-record-position = Row { $row } ({ $index } of { $count })
view-transposed-cut = Showing the first { $count } rows as columns.
view-text-copy = Copy as text
view-chart = Chart
view-map = Map
chart-title = Chart
chart-type = Chart type
chart-kind-line = Line
chart-kind-area = Area
chart-kind-bar = Bar
chart-kind-scatter = Scatter
chart-kind-pie = Pie
chart-x = X axis
chart-row-number = Row number
chart-values = Values
chart-split = Split into series by
chart-no-split = No split
chart-aggregation = Combine rows with the same x
chart-agg-none = None (one point per row)
chart-agg-sum = Sum
chart-agg-avg = Average
chart-agg-count = Count
chart-agg-min = Min
chart-agg-max = Max
chart-sort = Order of categories
chart-sort-result = As in the result
chart-sort-x-asc = By x, ascending
chart-sort-x-desc = By x, descending
chart-sort-value-asc = By value, ascending
chart-sort-value-desc = By value, descending
chart-export-png = PNG
chart-export-svg = SVG
chart-exported = Chart saved.
chart-export-failed = Could not save the chart: { $message }
chart-building = Building the chart…
chart-empty = Nothing to draw: no row has both an x and a value.
chart-no-value = Choose a value column, or Count to count rows.
chart-unknown-column = The column { $column } is not in this result. Choose another.
chart-not-numeric = The column { $column } is not numeric. Choose Count, or a numeric column.
chart-tooltip-value = Value: { $value }
chart-tooltip-row = Row { $row }
chart-points = { $count ->
    [one] 1 point
   *[other] { $count } points
}
chart-skipped = { $count ->
    [one] 1 row left out (NULL or not a number)
   *[other] { $count } rows left out (NULL or not a number)
}
chart-dropped-series = { $count ->
    [one] 1 more series not shown
   *[other] { $count } more series not shown
}
chart-truncated = The result is truncated: the chart shows the fetched rows only.
chart-hint = Scroll to zoom, drag to pan, double-click to reset
chart-reset-zoom = Reset zoom

## Map of a query result (Phase 12m)
geo-location = Location
geo-latitude = Latitude
geo-longitude = Longitude
geo-lat-lon = Latitude and longitude columns
geo-fit = Fit to data
geo-building = Building the map…
geo-no-location = Nothing to map: the result has no geometry column. Pick latitude and longitude columns.
geo-empty = No row has a location to draw.
geo-features = { $count ->
    [one] 1 feature
   *[other] { $count } features
}
geo-skipped = { $count ->
    [one] 1 row without a usable location
   *[other] { $count } rows without a usable location
}
geo-empty-rows = { $count ->
    [one] 1 empty geometry
   *[other] { $count } empty geometries
}
geo-other-srid = { $count ->
    [one] 1 row in another SRID left out
   *[other] { $count } rows in another SRID left out
}
geo-planar-srid = SRID { $srid }: drawn as plain x/y, without map tiles
geo-planar = No SRID: drawn as plain x/y, without map tiles
geo-truncated = The result is truncated: the map shows the fetched rows only.
geo-hint = Scroll to zoom, drag to pan, click to select, double-click to fit
geo-tooltip-row = Row { $row }
geo-unknown-column = The column { $column } is not in this result.
geo-not-geometry = The column { $column } is not a geometry or geography column.
geo-not-numeric = The column { $column } is not numeric.
connections-form-choose-folder = Choose an existing folder

## Value editor (Phase 12g)
value-edit-title = Edit { $column }
value-was-null = was NULL
value-format = Format
value-validate = Validate
value-valid = Looks valid. The server checks it again when you apply.
value-json-invalid = This is not valid JSON.
value-xml-invalid = Not well-formed XML at line { $line }, column { $column }: { $message }
value-wrap = Wrap lines
value-lines = { $lines } lines · { $chars } characters
value-load-file = Load from file…
value-save-file = Save to file…
value-loaded = Loaded { $size }. Save to put it in the pending changes.
value-saved-file = Saved the value to the file.
value-file-error = Could not use the file: { $message }
value-add-element = Add element
value-bit-invalid = Type a whole number or a bit string such as b'101' that fits in { $bits } bits.
value-empty-label = (empty text)
value-set-null = Set NULL
value-cancel = Cancel
value-save = Save

## Bulk editing and auto-submit (Phase 12h)
bulk-set-title = Set { $count ->
    [one] 1 cell
   *[other] { $count } cells
} to
bulk-set = Set
paste-mapping-title = Paste as new rows
paste-mapping-help = Choose the column each pasted column goes into. Columns you skip keep their default.
paste-skip = Skip
paste-header-cell = header: { $name }
paste-first-row-header = The first row names the columns (it is not added)
paste-add-rows = Add { $count ->
    [one] 1 row
   *[other] { $count } rows
}
auto-submit = Auto-submit
auto-submit-tooltip = Apply each row change as soon as you finish it, one transaction per row
auto-submit-title = Auto-submit
auto-submit-read-only = Auto-submit is not available: { $reason }.
auto-submit-prod-title = Turn on auto-submit for production?
auto-submit-prod-body = This connection is tagged production. With auto-submit on, each row change is applied as soon as you finish it, without the review step.
auto-submit-prod-ok = Turn on
auto-submit-not-applied = Not applied. Edit the row again to retry, or review and apply.
grid-header-primary-key = primary key

## Columns, formats, Copy as and find (Phase 12i)
columns-title = Columns
columns-frozen = { $count ->
    [0] No columns frozen
    [one] First column frozen
   *[other] First { $count } columns frozen
}
columns-reset = Reset layout
columns-not-saved = The column layout could not be saved: { $reason }
format-title = Format { $column }
format-none-for-type = This column's type has no display formats. Formats apply to numbers, dates and times, binary values and booleans.
format-grouping = Thousands separators
format-decimals = Decimals
format-decimals-as-is = As stored
format-pattern = Pattern
format-pattern-help = strftime fields, for example %d.%m.%Y %H:%M or %e %b %Y. Leave empty for the server's format.
format-zone = Time zone
format-zone-session = Session (as sent by the server)
format-zone-local = This computer
format-zone-utc = UTC
format-binary = Show as
format-binary-hex = Hex
format-binary-base64 = Base64
format-binary-text = Text (UTF-8)
format-bool = Show as
format-bool-text = true / false
format-bool-check-box = Check box
format-bad-decimals = Decimals must be a whole number from 0 to 20.
format-bad-pattern = The pattern has a field chrono does not know (see the strftime fields).
format-reset = Reset
format-cancel = Cancel
format-apply = Apply
copy-title = Copy
copy-loading = The table is still loading.
copy-only-virtual = Only virtual columns are selected, and this format writes SQL or uses a template. Select a column of the table too.
copy-select-first = Select a cell first.
copy-row-not-loaded = Row { $row } is not loaded yet; scroll to it first.
copy-not-available = Not available: { $reason }.
find-title = Find in the loaded rows
find-placeholder = Find in loaded rows
find-no-matches = No matches in the loaded rows
find-count = { $count ->
    [one] 1 match
   *[other] { $count } matches
} in the loaded rows
find-position = { $current } of { $count }
find-previous = Previous match
find-next = Next match
find-close = Close
find-server-side = Search server-side
find-server-side-tooltip = Filter the whole table to rows where a shown column contains the text

# Workspaces (ADR-085)
workspace-open-folder = Open folder
workspace-open-failed = Could not open the folder
workspace-close = Close workspace
workspace-choose-folder = Choose folder…
workspace-recent = Recent folders
connections-workspace-badge = Workspace
connections-form-save-in = Save in
connections-form-save-in-computer = This computer
connections-form-save-in-workspace = This workspace

files-side-explorer = Explorer
files-side-files = Files
files-scratches = Scratches
files-new-scratch = New scratch
files-new-file = New file…
files-new-folder = New folder…
files-rename = Rename…
files-delete = Move to trash
files-delete-title = Move { $name } to the trash?
files-delete-body = You can get it back from the trash of your computer.
files-attach = Attach folder…
files-detach = Detach folder
files-reveal = Show in file manager
files-refresh = Read folders again
files-ok = OK
files-failed = Not changed
files-name-empty = Type a name.
files-name-invalid = A name cannot start with a dot or contain a slash.
files-not-changeable = This folder is not changed from here.
files-into-itself = A folder cannot be moved into itself.
files-too-many-scratches = There are too many scratch files.
files-attach-no-folder = Open a folder as a workspace first.
files-attach-not-folder = That is not a folder.
files-attach-listed = That folder is already listed.

files-delete-unsaved = It is open with changes that are not saved. The text stays in its tab, and saving writes the file again.
file-not-opened = Could not open the file
file-not-saved = { $name } was not saved
file-leads-out = This is a link to a place outside the workspace folder, so SaveSlot does not write through it.
file-reload = Reload from disk
file-changed-banner = This file changed on disk. Saving asks before replacing it.
file-gone-banner = This file was deleted or moved. Saving writes it again.
file-overwrite-title = Replace { $name } on disk?
file-overwrite-body = It changed since it was opened here. Saving replaces those changes with your text.
file-overwrite = Replace
file-recreate-title = Create { $name } again?
file-recreate-body = The file was deleted or moved. Saving writes your text to a new file there.
file-recreate = Create
file-close-title = Close { $name }?
file-close-body = Its changes are not saved. Closing discards them.
file-discard = Discard changes
file-quit-title = Quit with unsaved files?
file-quit-body = { $count ->
    [one] One file has changes that are not saved. They come back when you next connect.
   *[other] { $count } files have changes that are not saved. They come back when you next connect.
}
file-quit-ok = Quit

unkept-title = Your unsaved text is not being kept
unkept-body = { $why } Text you type in consoles and unsaved files will be lost when SaveSlot closes. Save it to a file or copy it.
unkept-quit-title = Quit and lose unsaved text?
unkept-quit-body = { $why } Text in your consoles or unsaved files could not be kept, so quitting loses it. To keep it, cancel and save it to a file or copy it.
unkept-disconnect = { $why } Text in your consoles or unsaved files could not be kept, so disconnecting loses it. To keep it, cancel and save it to a file or copy it.

run-config-no-workspace = No folder is open.
run-config-none = There are no run configurations yet. Make one with the Run button in the title bar.
run-config-not-moved = The run configurations were not updated
run-config-file-gone = { $file } is not there any more.
run-config-file-outside = { $file } is outside the workspace.
run-config-no-file = It names no file to run.
run-config-source-gone = Its data source is not there any more.
run-config-busy = A statement is still running in this tab. Nothing else has run.
run-config-open-transaction = This tab has an open transaction. Commit it or roll it back, then run the configuration again. Nothing has run.
run-config-no-schemas = The configuration asks for the schema { $schema }, which cannot be chosen on this data source. Nothing has run.
run-config-schema-set = Schema { $schema }, from the run configuration.
run-config-smart-on-production = This connection is tagged production, so this shared configuration runs in Smart mode, not Auto-commit.
run-config-stops-on-production = This connection is tagged production, so this shared configuration stops at the first error.
run-config-not-run = Nothing has run
run-config-changed = { $name } was changed. Look at it and run it again.
run-config-deleted = { $name } is not there any more.
run-config-cannot-run = { $name } cannot run
run-config-too-large = { $file } is larger than 8 MiB. Use Run SQL script… for it.
run-config-elsewhere = { $name } runs on { $source }
run-config-elsewhere-body = You are connected to { $current }. Nothing has run.
run-config-switched = Connected to { $source }
run-config-switched-body = { $name } has not run yet. Run it when you are ready.
run-config-run = Run…
run-config-run-named = Run { $name }
run-config-run-tip = Run { $name } on { $source }
run-config-choose = Choose a run configuration
run-config-here = This workspace
run-config-computer = This computer
run-config-save-tab = Save this tab as a configuration…
run-config-edit-all = Edit configurations…
run-config-edit = Edit…
run-config-no-tab = No script to save
run-config-no-tab-body = Open a SQL file or a console first.
run-config-empty-tab = { $name } is empty. Type a script first.
run-config-title = Run configurations
run-config-new = New configuration
run-config-duplicate = Duplicate
run-config-copy = { $name } copy
run-config-delete = Delete
run-config-delete-title = Delete { $name }?
run-config-delete-body = Its script stays.
run-config-name = Name
run-config-save-in = Save in
run-config-runs = Runs
run-config-nothing-chosen = Nothing chosen
run-config-use-tab = Use the script in { $name }
run-config-repair = Choose another script, or put the file back.
run-config-repair-none = Choose a script for it.
run-config-breaks-one = The run configuration { $name } uses it and will stop working.
run-config-breaks = These run configurations use it and will stop working: { $names }.
run-config-breaks-more = These run configurations use it and will stop working: { $names } and { $count } more.
run-config-copy-of = A copy of { $name }. Later changes there do not affect it.
run-config-choose-file = Choose file…
run-config-source = Data source
run-config-unknown-source = a data source that is not there any more
run-config-set-elsewhere = This file is set to { $source }, so it will not run here.
run-config-database = Database
run-config-schema = Schema
run-config-empty-means = Left empty, what the file or its tab says is used.
run-config-transactions = Transactions
run-config-as-connection = As the connection
run-config-stop = Stop when a statement fails
run-config-parameters = Parameters
run-config-value-saved = saved
run-config-value-asked = asks each time
run-config-value-secret = never saved
run-config-value-unused = unused
run-config-value-remove = Remove this value
run-config-cancel = Cancel
run-config-save = Save
run-config-save-run = Save and run
run-config-not-saved = Nothing was changed: { $why }
run-config-discard-title = Discard your changes?
run-config-discard-body = This configuration has changes that are not saved.
run-config-discard = Discard
run-config-keep-editing = Keep editing
run-config-replace-title = This configuration was changed meanwhile
run-config-replace-body = Somebody else, or another window, changed or deleted it since you opened it. Replace it with yours?
run-config-replace = Replace
run-config-source-ddl = { $source } is a folder of DDL files, so nothing can run on it.

mapping-title = Data source for { $name }
mapping-menu = Data source…
mapping-button = Data source
mapping-source = Data source
mapping-database = Database
mapping-schema = Schema
mapping-inherit = As the folder above
mapping-unknown-source = a data source that is not in this workspace
mapping-save = Save
mapping-not-saved = The mapping was not saved
mapping-schema-set = Schema { $schema }, as the file is mapped.
file-elsewhere-banner = This file is for { $name }. Connect to it to run the file.
file-elsewhere-banner-ddl = This file is for { $name }, a folder of DDL files.
file-switch-source = Switch to { $name }
file-not-run-elsewhere = This file is mapped to { $name }, not to the data source you are connected to.

history-show = Local history
history-title = Local history of { $name }
history-current = Current text
history-restore = Restore
history-pin = Compare from here
history-unpin = Compare with current
history-label = Name…
history-delete = Delete
history-empty = No snapshots yet. One is kept when you save or run, and while you type.
history-before-restore = before a restore
history-before-migration = before a migration script
history-before-action = before { $action }
history-not-restored = The snapshot was not restored
history-reason-save = Saved
history-reason-run = Run
history-reason-external = From disk
history-reason-interval = While editing
history-reason-refactor = Before a refactoring
history-reason-migration = Before a migration script
history-reason-restore = Before a restore
history-reason-manual = Tab closed
ddl-folder = DDL folder
ddl-folder-found = { $objects } in { $schemas }
ddl-folder-objects = { $count ->
    [one] 1 object
   *[other] { $count } objects
}
ddl-folder-schemas = { $count ->
    [one] 1 schema
   *[other] { $count } schemas
}
ddl-folder-statements-unread = { $count ->
    [one] 1 statement not read
   *[other] { $count } statements not read
}
ddl-folder-files-unread = { $count ->
    [one] 1 file not read
   *[other] { $count } files not read
}
ddl-folder-references-missing = { $count ->
    [one] 1 reference to a table no file defines
   *[other] { $count } references to tables no file defines
}
ddl-folder-reading = Reading the files…
ddl-folder-empty = No objects in these files
ddl-folder-unread = { $count } not read
ddl-folder-not-one = { $name } is not a folder of DDL files.
ddl-folder-outside-workspace = { $folder } leads outside the workspace, so it is not read.
ddl-folder-not-read = The folder was not read
ddl-folder-kept = { $why } The last structure stays. If it does not update once this is fixed, refresh.
ddl-folder-ready = SQL here is checked against the files. To run it, connect to a server.
ddl-folder-nothing-to-open = Nothing to open
needs-server = This needs a server
ddl-folder-no-place = No file defines { $name }.
ddl-problems-title = Problems
ddl-problems-zero = No problems
ddl-problems-count = { $count ->
    [one] 1 problem in this folder
   *[other] { $count } problems in this folder
}
ddl-problems-hint = What was not read is missing from the explorer. Click a line to open its file there.
ddl-problems-show-skipped = { $count ->
    [0] Show skipped
   *[other] Show skipped ({ $count })
}
ddl-problems-not-read = Not read
ddl-problems-skipped = Skipped
ddl-problems-none = Everything in this folder was read.
ddl-problems-only-skipped = { $count ->
    [one] Nothing is missing. 1 statement was skipped on purpose; turn on Show skipped to see it.
   *[other] Nothing is missing. { $count } statements were skipped on purpose; turn on Show skipped to see them.
}
ddl-problems-outside = { $file } leads outside the folder, so it is not opened.
ddl-problems-not-a-file = { $file } is not a file, so it is not opened.
status-problems-tip = Show what could not be read
compare-left = Left
compare-right = Right
compare-kind-database = Database
compare-kind-snapshot = Snapshot
compare-kind-files = DDL files
compare-delete-snapshot = Delete snapshot
compare-choose-folder = Choose folder…
compare-no-folder = No folder chosen
compare-script-makes = The script makes
compare-left-to-right = left like right
compare-right-to-left = right like left
compare-also = Compare also
compare-owners = Owners
compare-grants = Grants
compare-reading = Reading…
compare-reading-schema = Reading { $name }…
compare-start = Nothing compared yet
compare-start-hint = Choose what is on the left and on the right, then press Compare. Nothing is changed: you get the differences and a script to look at.
compare-count = { $count ->
    [0] No differences
    [one] 1 difference
   *[other] { $count } differences
}
compare-all-kinds = all
compare-destructive-only = Destructive only
compare-show-equal = Show equal objects
compare-destructive = Destructive: { $why }
compare-only-left = Only on the left
compare-only-right = Only on the right
compare-different = Different
compare-equal = Equal
compare-will-drop = dropped
compare-will-create = created
compare-will-change = changed
compare-no-differences = The two sides are the same
compare-no-differences-hint = There is nothing for a script to change.
compare-unread = { $count ->
    [one] 1 statement or file was not read, so the differences below may be wrong
   *[other] { $count } statements or files were not read, so the differences below may be wrong
}
compare-script = Migration script
compare-script-count = { $ticked } of { $count } differences ticked
compare-copy = Copy SQL
compare-open-console = Open in console
compare-save = Save to file…
compare-source = DDL source
compare-source-label = DDL source { $name }
compare-source-choose = { $side ->
    [left] Choose a DDL source for the left side.
   *[right] Choose a DDL source for the right side.
}
compare-no-sources = No DDL folders to choose from. To add one, disconnect, choose New connection, and then DDL folder.
compare-defines-nothing = The files of { $name } define nothing in the schema { $schema }. The two sides are compared by schema name.
compare-other-schema = If the files write names without a schema, choose DDL files and then this folder: such names are then read as { $schema }, and the files in name order.
compare-first-unread = { $more ->
    [0] Not read: { $what }.
    [one] Not read: { $what }, and 1 more.
   *[other] Not read: { $what }, and { $more } more.
}
compare-unread-of = { $side ->
    [left] Left: { $what }
   *[right] Right: { $what }
}
session-limit = Session limit
objects-not-refreshed = Objects not refreshed
workspace-polling = The folder cannot be watched, so changes are checked every few seconds
usages-before-rename = before renaming to { $name }
usages-in-database = in the database, not changed here
usages-from-ddl = as read from the DDL files, not changed here
usages-scope = Open tabs, every file of the workspace and the database
usages-scope-ddl = Open tabs, every file of the workspace and the objects read from the DDL files

bookmarks-title = Bookmarks
bookmarks-empty = No bookmarks yet. Press { $keys } on a line, or on an object in the explorer.
bookmarks-empty-no-shortcut = No bookmarks yet. Use Find action to add one on a line, or on an object in the explorer.
bookmarks-remove = Remove
bookmarks-mnemonic = A digit or letter for this line
bookmarks-gone = The bookmarked object is not there

git-head = At HEAD
git-diff-title = Changes since the last commit
git-diff-head = Diff with HEAD
status-git-tip = The Git branch of the workspace. SaveSlot only reads the repository.
status-git-problem = Git: not readable
status-git-problem-tip = SaveSlot cannot read this repository, so it shows no Git status: { $why }

file-not-run-closed = Not run: this file is mapped to a data source of the workspace in { $folder }. Open that folder to run it.
file-not-run-unreadable = Not run: workspace.toml cannot be read, so which data source this file is for is unknown. Fix it and open the folder again.
history-not-kept = What the file holds now could not be kept in local history, so it was not replaced.

newer-files-title = SaveSlot { $version } can't open your files
newer-files-body = A newer SaveSlot saved them. Nothing has been changed.
newer-files-needs = needs SaveSlot { $needs } or newer
newer-files-needs-unknown = needs a newer SaveSlot
newer-files-install-that = Install that version to carry on.
newer-files-install-newest = Install the newest SaveSlot to carry on.
newer-files-open-folder = Open folder
newer-files-quit = Quit

# Keyboard shortcuts (help.rs)
shortcuts-changed = changed
keymap-notice-title = Shortcuts
keymap-not-moved = Your own shortcuts could not be moved to keymap.toml: { $why } They work until you quit, and SaveSlot tries again at the next start.
keymap-not-all-moved = Your own shortcuts are in keymap.toml now. These could not be moved: { $list }

# External tools (tools_page.rs, main_window/external_tool.rs)
tools-edit = Edit external tools…
tools-new = New tool
tools-duplicate = Duplicate
tools-delete = Delete
tools-copy = { $name } copy
tools-none = No tools yet. Add one with the plus button below the list.
tools-name = Name
tools-program = Program
tools-browse = Choose…
tools-arguments = Arguments
tools-arguments-hint = One argument per line. Spaces belong to it, and quotes are not needed.
tools-no-password = A tool never gets the password.
tools-folder = Working folder
tools-folder-hint = Empty: the folder of the file in front, then the workspace, then your home folder.
tools-output = Output
tools-tasks = Background tasks
tools-console = New console
tools-problem = Cannot be saved: { $why }.
tools-not-saved = External tools were not saved
tools-one = External tool
tools-choose = Run an external tool
tools-none-to-run = No external tools yet. Add one in Settings → External tools.
tools-not-run = { $tool } did not run
tools-missing-value = It uses { $placeholder }, but { $why }.
tools-no-file = the tab in front is not a saved file
tools-file-gone = { $file } is not there any more
tools-path-not-text = its path holds characters that are not text
tools-no-selection = nothing is selected
tools-value-misread = “{ $value }” could be read as an option by the program
tools-source-has-no = { $source } has no { $what }
tools-host = host
tools-port = port
tools-user = user
tools-database = database
tools-folder-not-full = Its working folder is not a full path.
tools-no-folder = There is no folder to run it in. Give it one in Settings → External tools.
tools-not-found = { $program } was not found. Give its full path in Settings → External tools.
tools-save-first = Save { $file } first?
tools-save-first-body = { $tool } reads the file on disk, which does not have your changes yet.
tools-save-and-run = Save and run
tools-failed = { $tool } failed with exit code { $code }
tools-failed-body = What it wrote is in Background tasks.
tools-exit-code = exit code { $code }
tools-not-finished = { $tool } did not finish
tools-ended = It was ended from outside SaveSlot.
tools-no-window = The connection was closed, so there was no place for a console with its output.
tools-show-output = Show output
tools-wrote-nothing = { $tool } has finished
tools-wrote-nothing-body = It wrote nothing, so no console was opened.
tools-added-meanwhile = tools.toml has another tool named { $name } now. Give this one another name.

# Keymap page (keymap_page.rs)
keymap-change = Change shortcuts…
keymap-search = Search for a command, for example “format”
keymap-preset = Shortcuts as in
keymap-column-command = Command
keymap-column-keys = Shortcut
keymap-or = or
keymap-found = { $count ->
    [one] 1 command has “{ $query }”
   *[other] { $count } commands have “{ $query }”
}
keymap-found-keys = { $count ->
    [one] { $keys } runs 1 command
   *[other] { $keys } runs { $count } commands
}
keymap-nothing = No command found
keymap-nothing-hint = Try another word for what you want to do, or press the keys to see what they run.
keymap-changed-only = Changed only
keymap-reset-all = Reset all
keymap-reset = Reset the shortcuts of { $command }
keymap-count-changed = { $count } changed
keymap-count-conflicts = { $count ->
    [one] { $count } conflict
   *[other] { $count } conflicts
 }
keymap-changed = changed
keymap-conflict = conflict
keymap-fixed = Fixed
keymap-none = No shortcut
keymap-taken = { $keys } is { $command }
keymap-problems = Not used from keymap.toml
keymap-not-saved = Shortcuts were not saved
keymap-fixed-move = Move the cursor and select
keymap-fixed-move-keys = Arrows, Home, End, Page Up, Page Down, also with Shift
keymap-fixed-delete = Delete a character or the selection
keymap-fixed-accept = Accept or start a new line, and cancel
keymap-fixed-tab = Indent, or go to the next field
keymap-press = Find by pressing keys
keymap-press-prompt = Press the shortcut you want to look up
keymap-press-stop = Search by name
keymap-listening = Press the keys. A second step is possible.
keymap-listening-title = Press the new shortcut
keymap-listening-hint = Hold the keys down together.
keymap-listening-next = Press another key for a second step, or wait a moment.
keymap-listening-more = { $keys }, then another key or a short wait.
keymap-add = Add shortcut
keymap-remove = Remove { $keys }
keymap-remove-short = Remove
keymap-current = Shortcuts of this command
keymap-works-in = Works in: { $area }
keymap-verdict-last = This is its last shortcut
keymap-verdict-refused = This shortcut cannot be used
keymap-verdict-taken = This shortcut is taken
keymap-verdict-note = Before you use it
keymap-verdict-clash = Two commands want the same shortcut
keymap-use = Use { $keys }
keymap-use-and-remove = Also remove it from { $command }
keymap-other-keys = Choose other keys
keymap-take = Take it from { $command }
keymap-has-it = { $keys } is a shortcut of this command already.
keymap-same-area = { $keys } is { $command } in { $area }.
keymap-inner-area = { $area }: { $keys } is { $command } there.
keymap-outer-area = { $area }: { $keys } is { $command }. Here this command takes its place.
keymap-also-set = { $keys } is also set for { $command }.
keymap-remove-from = Remove { $keys } from { $command }
keymap-waits = { $short } waits a moment, because { $long } starts with it.
keymap-system = Your system may take { $keys } for itself. Then SaveSlot never sees it.
keymap-ask-last = { $command } would have no shortcut.
keymap-ask-keep = Keep it
keymap-ask-go-on = Go on

# Importing connections of other tools
import-connections-title = Import connections
import-connections-from = Import from
import-connections-choose-file = Choose file…
import-connections-looking = Looking for connections…
import-connections-name = Connection
import-connections-user = User
import-connections-user-of = User for { $name }
import-connections-status = Status
import-connections-proxy = { $address } through the { $kind } { $proxy }
import-connections-ready = Ready
import-connections-needs-user = Needs a user
import-connections-check = Check first
import-connections-known = Already there
import-connections-cannot = Not possible
import-connections-program = Program
import-connections-its-file = File to choose
import-connections-one-user = One user for all ticked connections without one
import-connections-use-for-all = Use for all ticked
import-connections-passwords = Passwords are not imported. SaveSlot asks when you connect.
import-connections-go = { $n ->
    [0] Import
    [one] Import 1 connection
   *[other] Import { $n } connections
}
import-connections-none-ticked = Tick the connections to import
import-connections-need-user = { $n ->
    [one] 1 connection needs a user
   *[other] { $n } connections need a user
}
import-connections-nothing-found = No connections of another program were found
import-connections-nothing-found-hint = SaveSlot looked where DBeaver, DataGrip and Beekeeper Studio usually keep them. If yours are elsewhere, choose their file.
import-connections-empty-file = There are no connections in this file.
import-connections-credentials = This file holds DBeaver's passwords, so SaveSlot does not open it. Choose data-sources.json in the same folder.
import-connections-encrypted = DBeaver encrypted this project, so SaveSlot cannot read it.
import-connections-not-recognised = No connections of DBeaver, DataGrip or Beekeeper Studio are in this file.
import-connections-damaged = This file is damaged, so SaveSlot cannot read it.
import-connections-too-large = This file is too large to read.
import-connections-unreadable = Could not read the file: { $why }
import-connections-failed = Nothing was imported: { $why }
import-connections-done = { $n ->
    [one] 1 connection was imported
   *[other] { $n } connections were imported
}
import-connections-group-out = Not imported
import-connections-group-changed = Imported with changes
import-connections-not-imported = { $name } (not imported)
import-connections-copy = Copy report
import-connections-close = Close
import-connections-production = Production
import-connections-staging = Staging
import-connections-ssh = Uses an SSH tunnel, which SaveSlot does not have. Without it, this may reach a different database.
import-connections-tunnel = Uses a tunnel or proxy SaveSlot does not have. Without it, this may reach a different database.
import-connections-settings-unknown = DataGrip keeps its SSH and TLS settings in dataSources.local.xml, which was not found or does not have them. With an SSH tunnel, this may reach a different database.
import-connections-have = You already have it as "{ $name }"
import-connections-same = Goes to the same database as "{ $name }" in this list
import-connections-not-shareable = Uses a client certificate, or another setting a workspace cannot share. Save it on this computer instead.
import-connections-engine = SaveSlot does not support { $name }
import-connections-no-engine = SaveSlot does not know its type of database
import-connections-no-address = Its address is missing or cannot be read
import-connections-bad-port = Its port is not a number from 1 to 65535
import-connections-several-hosts = Has several hosts; SaveSlot connects to one
import-connections-variable = Its address has a variable that only the other tool can fill in
import-connections-socket = Uses a socket file, which works for MySQL and MariaDB only
import-connections-tls-mode = Has a TLS mode SaveSlot does not know
import-connections-missing-profile = Its network profile is not in this file
import-connections-cloud = Belongs to a cloud workspace of Beekeeper Studio
import-connections-missing-file = A file it needs was not found: { $path }
import-connections-note-proxy-user = The user of the proxy was not carried over
import-connections-note-tls-host = TLS now checks the name of the host as well
import-connections-note-key-store = Its certificates are in a key store or pasted in. Save them as files and choose them.
import-connections-note-key-format = Its client key is not a PEM file, so the client certificate was left out
import-connections-note-half-certificate = It has only one of client certificate and key, so both were left out
import-connections-note-sign-in = Its way to sign in was not carried over. SaveSlot asks for a password.
import-connections-note-startup = Start-up SQL was not carried over
import-connections-note-commands = Shell commands were not carried over
import-connections-note-folder = Its folder was shortened
import-connections-note-parameters = Parameters not carried over: { $names }
import-connections-note-other-parameters = Other parameters were not carried over

# Export and import of the settings (archive_dialogs.rs)
archive-export-settings = Export settings…
archive-import-settings = Import settings…
archive-save-first = Save or cancel your changes in Settings first.
archive-close-connection = Save or close the connection you are editing first.
archive-close-dialog = Close what is open in the window first.
archive-settings = Settings
archive-keymap = Shortcuts
archive-code-style = Code style
archive-inspections = Inspections
archive-templates = Live templates
archive-extractors = Extractors
archive-themes = Themes
archive-tools = External tools
archive-data-sources = Data sources
archive-reading = Reading…
archive-open-folder = Open folder
archive-close = Close
archive-does-not-come-along = This does not come along
archive-export-title = Export settings
archive-export-go = Export…
archive-items = { $n ->
    [one] 1 item
   *[other] { $n } items
}
archive-choose = Choose what goes into the file.
archive-chosen = { $n } of { $all } parts chosen
archive-nothing-own = You have nothing of your own in { $names }.
archive-list = { $first } and { $last }
archive-holds = The file holds names of servers, users and folders, but no passwords.
archive-exported = Settings exported
archive-nothing-exported = Nothing was exported
archive-secret = { $item } looks like it holds { $what }. Remove it there, or untick { $section }.
archive-not-exported = The file could not be written: { $why }.
archive-import-title = Import settings
archive-import-go = Import
archive-other-file = Choose another file…
archive-made-by = Made by SaveSlot { $version }
archive-not-read = This file cannot be imported
archive-newer = This file needs a newer SaveSlot
archive-newer-needs = It needs SaveSlot { $needs } or newer, and this is { $version }. Update SaveSlot, then import the file again.
archive-newer-update = This is SaveSlot { $version }. Update SaveSlot, then import the file again.
archive-item-new = New
archive-item-changed = Changed
archive-new = { $n } new
archive-changes = { $n ->
    [one] 1 change
   *[other] { $n } changes
}
archive-same = { $n } the same
archive-left-out = { $n } left out
archive-left-out-title = Left out
archive-have-all = nothing to import: you have all { $n }
archive-taken-over = Imported
archive-show = Show
archive-show-of = Show { $name }
archive-hide = Hide
archive-hide-of = Hide { $name }
archive-compare = Compare
archive-compare-of = Compare { $name }
archive-here = On this computer
archive-in-file = In the file
archive-empty = empty
archive-on = on
archive-off = off
archive-color-dark = SQL colour on dark: { $part }
archive-color-light = SQL colour on light: { $part }
archive-rule = Rule { $rule }
archive-careful = Look at these first
archive-careful-hint = They start programs, run SQL, read secrets or allow more than now. Tick only what you know.
archive-tick-all = Tick all
archive-tick-none = Tick none
archive-careful-tool = Tool { $name }
archive-careful-script = Startup script of { $name }
archive-careful-sets = SET lines of { $name }
archive-careful-password = Password of { $name }
archive-careful-certificate = Client certificate of { $name }
archive-careful-options = Server options of { $name }
archive-nothing-deleted = Nothing of yours is deleted.
archive-nothing-new = There is nothing to import: you have all of it.
archive-changed-meanwhile = Something here was changed meanwhile, so nothing was imported yet. This is the new comparison.
archive-not-imported = Nothing was imported: { $why }.
archive-half-imported = The import stopped, and not every file could be put back: { $why }. The files as they were are in the folder before-import of the configuration folder.
archive-done = Settings imported
archive-done-nothing = Nothing was imported
archive-added = { $n } added
archive-changed = { $n } changed
archive-done-hint = An open connection keeps what it has until it connects again.

## Recording a PL/pgSQL run (Phase 17l)

record-run = Record run…
record-title = Record a run of { $name }
record-go = Record
record-statement = Statement to run
record-empty = Write the statement that calls or fires it.
record-more-than-one = Only one statement can be recorded.
record-transaction-command = Transaction commands cannot be recorded: the run is undone at the end.
record-not-in-transaction = This statement cannot be recorded, because it does not run in a transaction.
record-no-pasted = A parameter in braces is pasted as text. Write the value into the statement instead.
record-null = { $name } is NULL
record-routines = Routines to record
record-reading = Looking for the routines it calls…
record-list-failed = The routines could not be read: { $why }
record-more = It reaches more than { $most } routines. The others run, but are stepped over.
record-not-plpgsql = It is not in PL/pgSQL.
record-not-understood = Line { $line } is not understood, so it cannot be recorded.
record-ends-transaction = Line { $line } ends the transaction, so it cannot be recorded.
record-not-owner = Belongs to { $owner }
record-no-create = You may not create in schema { $schema }
record-undone = Everything the run does in the database is undone. Sequence numbers it uses stay used, and so does anything done outside the database.
record-logged = This server writes the values to its log.
record-production = This is a production connection. The run is undone, but it holds its locks until it ends.
record-guard-asks = Your guard rules ask before schema changes. The run is undone, but it holds its locks until it ends.
record-confirm = Record on this connection
record-read-only = This connection is read-only.
record-statement-blocked = The statement { $what }, and your guard rules do not allow that here.
record-blocked = Your guard rules do not allow schema changes here.
record-nothing-open = Nothing to record
record-nothing-open-hint = Open a PL/pgSQL function or procedure of a PostgreSQL connection first.
action-read-routines = Find what { $target } calls
recording-title = { $name } (recording)
recording-title-again = { $name } (recording { $n })
recording-running = Recording… { $count ->
    [one] 1 step
   *[other] { $count } steps
}
recording-cancel = Cancel
recording-cancelling = Cancelling and undoing the run…
recording-nothing-ran = Nothing was run
recording-not-connected = The connection for the recording could not be opened: { $why }
recording-old-strings = This server reads backslashes in plain strings the old way (standard_conforming_strings is off), so a run cannot be recorded.
recording-refused = The server refused the copy of { $name }: { $why }
recording-back = Back
recording-over = Over
recording-into = Into
recording-out = Out
recording-previous = Previous breakpoint
recording-next = Next breakpoint
recording-again = Record again
recording-position = Step { $step } of { $count }, line { $line } of { $name }
recording-at-start = Step { $step } of { $count }, { $name }
recording-at-caller = Step { $step } of { $count }. Shown: the caller, line { $line } of { $name }
recording-source = Source of { $name }
recording-too-many-steps = Stopped after { $count } steps.
recording-too-large = Stopped after { $mb } MB of values.
recording-cancelled = You cancelled the run. These are the steps up to there.
recording-connection-lost = The connection was lost. The server undoes the run by itself. { $why }
recording-failed = The run failed: { $why }
recording-failed-at = The run failed at line { $line } of { $name }: { $why }
recording-ends-transaction = The function called a procedure that ends the transaction. That cannot be recorded.
recording-not-entered = The run ended without entering the function.
recording-variables = Variables
recording-no-variables = It has no variables here.
recording-at-declare = Setting up its variables
recording-as-of = As of line { $line }
recording-changed = changed
recording-cut = cut after { $chars } characters
recording-open-record = Show the fields of { $name }
recording-close-record = Hide the fields of { $name }
recording-calls = Call stack
recording-call = { $name }, line { $line }
recording-call-starts = { $name }, setting up its variables
recording-messages = Messages ({ $count })
recording-message-step = Step { $step }
recording-message-later = later
recording-no-messages = The run sent no messages.
recording-result = Result
recording-no-result = The run has no result.
recording-first-rows = The first { $count } rows
recording-command = { $tag }, { $count ->
    [one] 1 row
   *[other] { $count } rows
}
