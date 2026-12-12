# Phase 13a: Spikes and decisions

| | |
|---|---|
| **Parent** | [Phase 13](phase-13-data-movement.md) §13.1 |
| **Depends on** | Phase 12 |
| **Unblocks** | 13b (transfer crate ADR), 13c (S18), 13d (template ADR), 13e (S17, S18) |
| **Size** | M |

## Goal

Settle the decisions the rest of Phase 13 builds on: where the transfer pipeline lives and how it crosses the async boundary, which template engine runs user extractors and how it is sandboxed, how fast `COPY` is on CockroachDB and what limits it, and what Excel and Parquet cost. No product code ships here.

## Work

- [x] **Spike S17: COPY on CockroachDB.** `tokio-postgres` `copy_in` with text and CSV formats against PostgreSQL and CockroachDB; throughput against batched multi-row `INSERT`; limits (transaction size, the atomic vs non-atomic COPY setting, behaviour on a bad row, cancel mid-COPY). Record in `docs/decisions/spikes.md`.
- [x] **Spike S18: Excel and Parquet.** `calamine` read (xlsx/xls/ods, dates, merged headers), `rust_xlsxwriter` streaming write (constant-memory mode), `parquet`/`arrow` write and read with dictionary encoding. Measure throughput, memory and release binary size; decide whether Parquet goes behind a default-on feature.
- [x] **ADR-049: `saveslot-transfer` crate and pipeline.** Crate boundaries and dependency direction, sync format readers/writers vs async database sources/sinks, the bounded channel and its default size, progress reporting to the task board, error policy, compression, and how `saveslot-app` drives it without owning a runtime.
- [x] **ADR-050: template engine for extractors.** MiniJinja in a sandbox (no file or network access, fuel limit, output size limit); the template context (stable from v0.10); `header`/`row`/`footer` so templates stream (macros, not blocks: see the notes).
- [x] Update CLAUDE.md (next free ADR, crate dependency notes) and `scripts/check-deps.sh` for the new crate's rules.

## Acceptance

1. `docs/decisions/spikes.md` has S17 and S18 with numbers, the machine, and works / limit / missing per requirement.
2. ADR-049 and ADR-050 are written; CLAUDE.md and `check-deps.sh` match ADR-049.

## Definition of done

13b to 13e can start without open architecture questions.

## Implementation notes

- Spike results: `docs/decisions/spikes.md` (S17, S18); harnesses in `spikes/copy`, `spikes/formats` and `spikes/template` (outside the workspace). Numbers are from one machine (Ryzen 9 7950X, WSL2, local Docker servers).
- **S17 changed the plan for CockroachDB.** `tokio-postgres` sends COPY through the extended protocol, which CockroachDB refuses (`XXUUU CopyFrom not supported in extended protocol mode`) on v26.3 and v26.4. COPY through the simple protocol works but is only 1.3–1.7× a 1,000-row INSERT, so CockroachDB loads with multi-row INSERT and only PostgreSQL uses COPY (ADR-049 §4, `Capabilities::COPY_FROM_STDIN`). §13.4's "PG/CRDB COPY" is amended accordingly.
- **S18:** Excel must use `rust_xlsxwriter`'s constant-memory worksheet (6 MB against 1.1 GB at 1M rows) and `calamine`'s streaming cells reader (5 MB against 469 MB). Parquet adds 8.8 MB to the stripped binary, so it sits behind a default-on `parquet` feature.
- **ADR-050:** MiniJinja 3.1 cannot render a block with a new context per row, so templates define `header()`, `row(row)` and `footer()` macros, called on one captured state per 5,000-row batch (fuel adds up over a state). The check streamed 1M rows in 1.75 s with 4 MB peak RSS; fuel, the missing loader and the recursion limit stop runaway or escaping templates.
- [ADR-049](../../decisions/ADR-049-transfer-pipeline.md) transfer crate and pipeline, [ADR-050](../../decisions/ADR-050-extractor-templates.md) extractor templates. CLAUDE.md lists `saveslot-transfer` (it arrives in 13b) and the next free ADR (ADR-051); `scripts/check-deps.sh` keeps it free of GPUI and of direct `tokio` dependencies.
- No dependency was added to the workspace: 13b to 13e add `rust_xlsxwriter`, `calamine`, `parquet`/`arrow`, `zstd`, `minijinja` and `chardetng` when they use them.
