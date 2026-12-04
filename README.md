# SaveSlot

A fast, native database client for PostgreSQL and CockroachDB, built with Rust, GPUI and GPUI Kit.

Status: phases 0–6 are implemented (connections, schema browser, data viewer, SQL editor, table structure, safe editing) and phase 7 (export, settings, shortcuts) is **partly done**: see `docs/phases/phase-7-export-and-polish.md` and `docs/perf/beta-baseline.md` for what remains. See `docs/` for the design and phase plans, and `CONTRIBUTING.md` to build and test.

Accessibility status: **not verified.** The interface scales (Settings → Interface size) and the main flows have keyboard shortcuts (F1 lists them), but screen-reader support (VoiceOver, Narrator/NVDA, Orca), focus order and contrast have not been checked on any platform.

```bash
cargo run -p saveslot-app            # --verbose for debug logs
cargo test --workspace
```
