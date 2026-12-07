# Phase 11m: Corpus, fuzzing and benchmarks

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.7 |
| **Depends on** | 11d for meaningful numbers; harness can start after 11b; formatter fuzz needs 11i |
| **Unblocks** | phase sign-off |
| **Size** | M |

## Goal

Prove the parser, analysis and formatter hold up on real SQL, and keep them from regressing.

## Work

- [ ] `crates/saveslot-sql/corpus/` fetch scripts for PostgreSQL regression `.sql` files, CockroachDB logic tests (statement extraction) and SQLite test SQL at pinned versions. Not committed; cached in CI; licences noted in third-party notices.
- [ ] Oracle job (PG only): `pg_query` as a dev-dependency in a **separate test crate** so it never reaches the product build, comparing statement boundaries and top-level statement kind. Report agreement; thresholds ≥ 99% boundaries and ≥ 95% known-node kinds by end of phase. Record results in `docs/metrics/parser.md`.
- [ ] Corpus gates: formatter idempotent on the whole corpus and comment-preserving (criterion 4); parser never panics and every byte is in the tree.
- [ ] Fuzz targets: lexer, parser (no panic, every byte in the tree), formatter (idempotence; token stream preserved modulo whitespace and keyword case). Document how to run them, and CI runs a short smoke. Track the 24 CPU-hour target for criterion 3.
- [ ] `criterion` benchmarks: parse a 50k-line file; analyse a 200-line statement against the 10k-table model; completion latency. Add thresholds that fail CI on large regressions.
- [ ] Add `--ignore`-style allow-list file for known-unparsed corpus statements, so the agreement number cannot silently improve or worsen.

## Acceptance

Parent criterion 3 (thresholds and fuzz hours), criterion 4 (corpus-wide) and the 50 ms completion budget are measured and recorded in `docs/metrics/parser.md`.
