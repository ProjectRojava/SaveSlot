# Parser, formatter and completion metrics

Measured on the development machine (Linux, release profile) while implementing Phase 11m.
Reproduce with `cargo bench -p saveslot-lang --features testing` and
`cargo test --release -p saveslot-lang perf_gates`.

## Latency

| What | Input | Measured | Fails CI above |
|---|---|---|---|
| Parse | 50 000 lines of mixed `SELECT`/`INSERT` | 76 ms | 750 ms (p95 of 5 runs) |
| Analyse | one 200-line `SELECT` joining 60 tables, model of 10 000 tables / 200 000 columns | 0.72 ms | 50 ms (p95 of 30) |
| Complete a column after `t.` | same model | 14 µs | 50 ms (p95 of 200) |

The thresholds are far above the measurements on purpose: they catch a quadratic slip, not a slow
runner. The 50 ms completion budget is the roadmap's; the engine uses a fraction of it, so the
editor's debounce and thread hand-off dominate what users feel.

## Corpus

| Corpus | Files | Parse without errors | Invariants |
|---|---|---|---|
| Repository SQL (`dev/fixtures`, recovery cases) | 49 | all except the recovery cases, which are broken on purpose | hold |
| Same files cut, spliced and duplicated at up to 40 positions each, four variants per position | a few thousand variants | not applicable | hold, formatting included |
| External corpus (`crates/saveslot-sql/corpus/fetch.sh`) | **not measured** | **not measured** | **not measured** |

Invariants (`saveslot-lang/src/invariants.rs`): parsing never panics and the tree holds every
byte; formatting keeps every token and comment in order and is idempotent.

The corpus gate found one gap, fixed in this phase: CockroachDB's `:::` type annotation
(`ARRAY[]:::INT4[]`) left a syntax error.

## What is not met

- **External corpus thresholds.** The fetch script is written but was not run: it downloads
  several hundred MB of third-party SQL, and the licences should be checked first. Until it runs,
  the parse-rate and formatter-on-corpus numbers above are for the repository's own small corpus.
- **`pg_query` oracle.** Comparing our parse/no-parse verdict with PostgreSQL's own parser needs
  `libpg_query` (a C build with clang) and the external corpus. Not implemented.
- **24 CPU-hours of fuzzing.** The three targets (`fuzz/`: lexer, parser, formatter) compile on
  stable, but running them needs `cargo-fuzz` on nightly, which this machine lacks. They have not
  been run. The nightly workflow runs each for five minutes; the stable test
  `damaged_corpus_files_keep_the_invariants` exercises the same properties on damaged corpus files
  in every `cargo test`.

Record the first external-corpus and fuzz results here when they exist.
