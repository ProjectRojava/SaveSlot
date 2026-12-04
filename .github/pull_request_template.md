## What and why

## How it was checked
- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (with PostgreSQL and CockroachDB running)
- [ ] `./scripts/check-deps.sh`
- [ ] Anything that touches the database was run against **both** PostgreSQL and CockroachDB
- [ ] User-visible change: `docs/user/` and `CHANGELOG.md` updated
- [ ] Non-obvious decision: ADR added under `docs/decisions/`

Beta freeze: only bug fixes, docs and release tooling are accepted. New features go to the `post-0.1` label.
