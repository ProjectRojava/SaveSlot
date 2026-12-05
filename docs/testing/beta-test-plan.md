# Beta test plan

Run this on every OS in the matrix (Linux X11 and Wayland, macOS 15+, Windows 10 and 11) against **PostgreSQL** and **CockroachDB** using a release artifact, not a debug build. Record each run in `beta-results-<version>.md` (copy the table there). A box is ticked only when someone did it; "not run" is a valid, honest result.

Fixtures: `dev/fixtures/` (`just db-up && just db-seed`). Secure variants: `dev/certs/README.md`.

## Automated (CI and local)

- [ ] `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-deps.sh`
- [ ] `cargo test --workspace` with PG and CRDB plain **and** TLS servers up (all four `SAVESLOT_TEST_*_URL` set)
- [ ] CI integration matrix green: PG 15, 16, 17, 18 × CockroachDB latest and previous major
- [ ] `cargo deny check` and `cargo audit` clean or documented (see SECURITY.md)
- [ ] Nightly: 10M-row export keeps memory within +150 MB (`export_perf`)

## Workflows (design §3)

**W1 Connect** (< 30 s, clear errors)
- [ ] Add from a URL; add from the form; Test shows version, TLS state and latency; Save; reconnect after restart
- [ ] Wrong password, wrong host, wrong port, TLS required but not offered, untrusted CA: each shows a specific message with expandable details
- [ ] `verify-full` with a wrong host name fails; `prefer` against a non-TLS server connects and the status bar says "no TLS"
- [ ] Password saved to the keychain and not found in any file (see Security below); with no keychain the form warns

**W2 Browse** (instant scroll, < 1 s pages on a LAN)
- [ ] Open a table with 1M+ rows (`big` fixture): scroll, jump to the end, sort by a column, sort by two, filter, bad filter shows the server error and keeps the rows
- [ ] Types fixture (`types_demo`): every type displays sensibly; NULL differs from empty string; JSON/bytea/long text open in the inspector
- [ ] Copy cell, range, with headers; paste into a spreadsheet
- [ ] Table with no primary key opens read-only with the reason; views, materialized views open

**W3 Query**
- [ ] Run a statement, run all, a script with an error in the middle (stop vs continue), `$$` bodies and comments do not break statement splitting
- [ ] Error position is highlighted at the right line/column (PG and CRDB)
- [ ] BEGIN … COMMIT/ROLLBACK shows the transaction badge; closing the tab or quitting with an open transaction asks
- [ ] History records statements; search; clear history in settings
- [ ] Result of 100k rows is capped with the "truncated" note; Export… from it exports everything

**W4 Edit** (never silently overwrite)
- [ ] Edit 3 cells in 2 rows, insert a row, delete a row: review dialog shows the exact SQL; apply; values on the server match
- [ ] Concurrent change: edit a row, change it from another session, apply → conflict shown on that row, nothing written
- [ ] NOT NULL / CHECK / unique / FK violation: whole apply rolled back, the cell is marked
- [ ] Read-only profile cannot edit; PROD-tagged profile requires the confirmation box
- [ ] Pending changes: sort, filter, refresh, close tab, disconnect, quit each ask first
- [ ] CockroachDB table without a key (hidden `rowid`) is editable

**W5 Export** (streams, flat memory)
- [ ] CSV of a 10M-row table: UI stays usable, memory flat, Cancel removes the partial file
- [ ] CSV opens correctly in LibreOffice and Excel (BOM on) with commas, quotes, newlines, unicode; NULL vs empty as chosen
- [ ] JSON typed output validates with `jq`; NDJSON line by line
- [ ] Export of a query that fails, of a script (refused), of a `DELETE` (refused)

**W6 Cancel** (UI never freezes, cancel within ~1 s)
- [ ] `select pg_sleep(60)` / `select generate_series(1, 2000000000)`: Cancel stops it, tab still usable
- [ ] Cancel a slow table page load and a count

## Data-safety drills
- [ ] Ambiguous commit: kill the server during Apply → "outcome unknown", table refreshed, changes kept, no retry
- [ ] CockroachDB contention: two sessions updating the same row; apply retries and reports the attempt count
- [ ] Read-only profile: `default_transaction_read_only` is enforced even for a hand-written `UPDATE` in the editor
- [ ] Quit with pending edits and with an open transaction

## Platform floor
- [ ] macOS 14 or older: documented minimum shown / clear failure
- [ ] Windows 10 22H2 starts
- [ ] Linux without Vulkan (VM, remote desktop): what the user sees is documented in troubleshooting
- [ ] Intel/AMD iGPU and NVIDIA on Linux (X11 and Wayland)

## Soak and resilience
- [ ] Connected for 8 h with a periodic query: memory growth, session still alive
- [ ] Laptop sleep/resume; network drop and reconnect (status bar, Reconnect works)

## Security review
- [ ] After a full run, search the config folder, data folder (history, logs, crash reports) and the terminal output for each password used
- [ ] `verify-full` cannot silently downgrade (wrong CA, wrong host, plain server)
- [ ] `cargo audit`, `cargo deny check`; THIRD-PARTY-NOTICES.md current (`scripts/gen-notices.py`)
- [ ] Release artifacts match `SHA256SUMS`

## Docs
- [ ] A person who did not write the docs follows README → install → quick start on a clean machine
