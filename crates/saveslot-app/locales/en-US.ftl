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
