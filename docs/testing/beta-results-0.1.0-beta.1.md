# Beta results: 0.1.0-beta.1

Status: **in progress.** Only the automated checks below were run (by the author, on one Linux machine). Everything else in `beta-test-plan.md` is **not run** until someone does it and records it here.

## Run on 2026-12-04, Linux x86_64 (Ubuntu, kernel 7.0, AMD Ryzen 7 5800H), commit of this release branch

| Check | Result |
|---|---|
| `cargo fmt --check`, `clippy -D warnings`, `check-deps.sh` | pass |
| `cargo test --workspace` against PostgreSQL 18, CockroachDB v26.4 (plain) and PostgreSQL 18 TLS, CockroachDB v26.4 secure | pass |
| `cargo deny check` | pass (advisories, bans, licenses, sources) |
| `cargo audit` | exit 0; 11 warnings (unmaintained/unsound crates, all transitive through GPUI / its dependencies; see SECURITY.md) |
| Secret-leak tests (store files, connection URL parsing, failed login message) | pass; the audit found and fixed one real leak (`?password=` in a URL was saved in `connections.toml`) |
| `scripts/package.sh` on Linux x86_64 | builds `saveslot-0.1.0-beta.1-linux-x86_64.tar.gz` (25 MB) + checksum; binary resolves all libraries; crash report carries version, hash and build date |
| `cargo deb` | builds `saveslot_0.1.0~beta.1-1_amd64.deb` |
| Test stability | Under heavy machine load two timing-sensitive tests failed once each (a CockroachDB `describe_table` speed guard, a UI wait of 5 s). The guard now takes the best of up to three rounds and the UI wait is 15 s; three further full-workspace runs were clean. The 150 ms guard still has a thin margin on CockroachDB (about 127 ms measured) |
| 10M-row export (driver + writer) | 632 MB, 37 s, memory +4 MB (PG) / +0 MB (CRDB) |

## Not run

Everything else: CI matrix for PG 15–17 and CockroachDB v26.3; the release workflow (never executed; no tag pushed); macOS and Windows and Linux aarch64 builds; Wayland vs X11; GPU/VM floor checks; managed services (CockroachDB Cloud, RDS, Cloud SQL, Neon, Supabase); the W1–W6 manual walkthroughs; data-safety drills with a killed server; the 8-hour soak and sleep/resume; screen-reader checks; a docs review by a second person.
