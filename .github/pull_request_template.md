## What and why

## How it was checked
- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (with PostgreSQL and CockroachDB running)
- [ ] `./scripts/check-deps.sh`
- [ ] Anything that touches the database was run against **both** PostgreSQL and CockroachDB
- [ ] User-visible change: `docs/user/` and `CHANGELOG.md` updated
- [ ] Non-obvious decision: ADR added under `docs/decisions/`

SaveSlot is in beta for the whole 0.x series (ADR-046): new features, fixes, docs and tooling are all welcome.
