# Performance baseline (Phase 7, in progress)

Numbers for v0.10 against every budget are in [v0.10.md](v0.10.md).

Hardware: AMD Ryzen 7 5800H, 30 GB RAM, NVMe SSD, Linux 7.0 (Ubuntu), release-agnostic debug test build, PostgreSQL 18 and CockroachDB (single node, insecure) in Docker on the same machine.

## Measured

| What | Result |
|---|---|
| Export 10,000,000 rows × 5 columns to CSV (driver + writer, no UI), PostgreSQL 18 | 632 MB in 36.9 s (271 k rows/s); RSS 9 MB → 14 MB (**+4 MB**) |
| The same on CockroachDB | 632 MB in 36.2 s (276 k rows/s); RSS 12 MB → 12 MB (**+0 MB**) |
| Cancel an export of a 2-billion-row statement | stops in well under 10 s on both servers, partial file removed |

Reproduce: `cargo test -p saveslot-transfer --test export_perf -- --ignored --nocapture` (`SAVESLOT_PERF_ROWS` changes the row count).

These numbers are for the streaming path only. They say nothing about the grid or the UI thread during an export.

## Not measured yet (design §14 targets still open)

Cold start, 500-table tree load, 100k-row scroll frame times, grid memory for 100k × 30 cells, UI responsiveness while exporting, and a release-profile run. `saveslot --perf` records the per-operation timings needed for these (connect, tree load, describe, page fetch, query, export);
they have to be collected by running the app on each platform.
