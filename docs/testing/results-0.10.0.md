# Results: 0.10.0

Status: **in progress.** Checked on 2026-12-29 on one Mac (Apple silicon) with a **local build** of commit `fb1c236`, not the downloaded files. The app ran from `scripts/package.sh`, with its own config and data folders, driven partly by accessibility actions and partly by simulated keys and mouse. What is not listed as run was not run.

## Automated checks

| Check | Result |
|---|---|
| `cargo fmt`, `clippy -D warnings`, `check-deps.sh` | pass |
| Tests on every engine | pass (app 994, core 1,813, drivers 461, transfer 82; 19 ignored). One CockroachDB admin view test timed out once under load, then passed 3 of 3 alone and in a full second run |
| CI and Integration on GitHub for `fb1c236` | pass |
| Package | checksum right, ad-hoc signature valid, version `0.10.0 (fb1c236025)`, starts |

## In a real window

| Check | Result |
|---|---|
| W1 Connect: paste a URL, test, save, connect; wrong password; closed port | pass; clear messages. No password in the config or data folder |
| W1 TLS required, server has none | **finding 3** |
| W2 Browse: 1,000,000-row table (121 ms), filter, bad filter, sort, all types, table without a key | pass, except **findings 4 and 5** |
| W3 Query: script with an error, `$$` body, failed transaction, error position | pass |
| W3 Close a tab with an open transaction | **finding 1** |
| W4 Edit: change a cell, review the SQL, apply after another session changed the row | pass: conflict reported, nothing written, edit kept. A successful apply was not run |
| W4 Disconnect and Discard with a pending change | pass, both ask |
| W6 Cancel `pg_sleep(60)` | pass, 359 ms; the tab stays usable |
| Production connection: `DELETE` without `WHERE` | pass: asks, Cancel has the focus. "Run in transaction and roll back" left all 50 rows; see **finding 2** |
| Read-only connection: `UPDATE` | pass, refused with the reason |
| CockroachDB, MySQL 8.4, SQLite: connect and query; MySQL script with an error | pass |
| DDL folder (17f): open, list what was not read, underline a wrong table, refuse to run | pass. Compare was not run |
| Run configurations (17g) | dialog opens; found by search. Running one was not run |
| Import connections (17h) from a made-up DBeaver file | pass: production mark, folder, unsupported Oracle, "Already there", report |
| Keymap page (17i) | opens. Changing a preset or a shortcut was not run |
| Themes (17j): dark, high contrast light, own theme, live reload | pass |
| External tools (17k) | pass, output in a new console. Settings export and import were not run |
| Record a PL/pgSQL run (17l): record, step over, step back, values | pass. Breakpoints were not run |
| Every settings page | Appearance, Editor, Keymap, External tools and Advanced open; the others were not opened |
| Upgrade: the v0.9.0 example files from the test suite, on a copy | starts; both config files unchanged, database opens. The window was not looked at |
| Logs of the walkthrough | no errors, no SQL or row data found |

## Findings

All ten are fixed on the `v0.10` branch after `fb1c236`, each with a test. The fixes were then checked in a real window (below), which turned up two more problems in the table view (11 and 12), also fixed with tests. With everything, `cargo fmt`, `clippy -D warnings`, `check-deps.sh` and the tests on every engine pass (3,374 passed, 19 ignored; the app's tests twice). Findings 1 to 10 describe `fb1c236`, and so do the pass marks in the tables above.

1. **"Commit and close" can lose changes without a word.** If the commit fails, the tab closes and nothing is said. Seen twice: a deferred foreign key that fails at `COMMIT` (SQLSTATE 23503, no row saved), and a transaction that had already failed. By the code, the same happens after 5 seconds without an answer. Enter in that dialog rolled back and closed the tab, although `docs/user/interface.md` says Enter cancels (seen in a test while fixing this; an earlier version of this line said Enter committed). (`main_window.rs`, `request_close_tab`)
2. **"Run in transaction and roll back" looks like a real delete.** The result says "DELETE 50, 50 row(s) affected" in green, with no word that it was rolled back. The Output tab was not checked.
3. TLS required but not offered: the headline is only "Could not connect. See the details…". The details have the reason.
4. After a filter is cleared, the row estimate is gone ("Total unknown") and the grid scrolls only about a page past what is loaded, until the table is opened again.
5. Sorting with `NULLS LAST` is refused with a message that blames `desc`.
6. Notices stay when they no longer apply. "This connection is read-only" was still shown over a MySQL and a SQLite connection that were not. They also cover buttons and tabs until closed.
7. Accessibility: connections in the list are missing from the accessibility tree, form fields are announced by their placeholder, and tab close buttons have no name.
8. Search everywhere and a double-click open a function read-only. The editor, and with it **Record run…**, is reached only by right-click or the "Edit source" command.
9. After a normal quit, history and drafts are still in `saveslot.db-wal`. Nothing is lost, but a copy of `saveslot.db` alone is nearly empty.
10. Small: "Result 1 (1 rows)"; the menu says "New query tab", the button "New query console"; a long MySQL error runs off the edge.
11. With a cell selected, typing in the **ORDER BY** field jumped into the cell: the rest of the sort text went into a cell editor, where Enter would have kept it as a change.
12. The **ORDER BY** field suggested `NULLS LAST`, which it then refused.

## The fixes in a real window

A local build of `fb1c236` with the fixes, not committed, on the same Mac.

| Finding | Checked | Result |
|---|---|---|
| 1 | SQLite, a deferred foreign key that fails at `COMMIT`; PostgreSQL, a failed transaction | pass: Cancel has the focus and Enter cancels; the failed commit keeps the tab, says so, and no row is saved; a failed transaction offers only Cancel and Rollback |
| 2 | `DELETE` on a production connection, "Run in transaction and roll back" | pass: says rolled back, 50 rows still there |
| 3 | TLS required, server has none | pass |
| 4 | 200,000-row table: filter, clear, page down | pass: the estimate is back; loading went past 3,500 rows. The end was not reached |
| 5 | `id desc nulls last` | pass |
| 6 | A notice, then disconnect | pass: it goes, and notices sit lower right |
| 7 | Accessibility tree | pass for the form fields and the tab close button. Connection rows are in the tree; their wording was read by the test only. Folders: test only. VoiceOver was not run |
| 8 | **Edit…** on a function's source | pass: the editor, with **Record run…** |
| 9 | Quit, then copy `saveslot.db` alone | pass: the copy holds all 12 history entries |
| 10 | "1 row", menu name, a long error | pass (the long error on PostgreSQL, not MySQL) |
| 11 | Type a sort with a cell selected; then type on a cell | pass: the sort stays in its field, and typing on a cell still edits it |
| 12 | Type `id desc nul` | pass: nothing is suggested |

The screen reader rows on Linux and Windows were not checked.

## Not run

- The release workflow rehearsal and the downloaded files, on any system; Windows and Linux windows.
- Saving a password in the keychain, and connecting with a saved one.
- A successful apply, a constraint violation, adding and deleting rows; the question on Refresh.
- A commit that gets no answer at all: not run, in a window or by a test of its own.
- W5 Export, a truncated large result, query history.
- Dark high contrast, following the system theme, and the 34 reworked screens one by one.
- The full path by keyboard only; VoiceOver.
- The upgrade on real v0.9 files.
- Killed server, sleep and resume, the 8-hour soak.
