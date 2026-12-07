
## Implementation notes

Decisions are in [ADR-027](../../decisions/ADR-027-completion-engine.md). The engine is `saveslot-lang::{completions, completions_with, signature_help, value_hints}`; position detection is in `cursor.rs`, candidates and ranking in `completion.rs`, keyword and built-in tables in `data.rs`.

- Differences from the plan: position detection reads tokens rather than the recovered tree (ADR-027); built-in functions come from a static table; usage frequency is passed in by the host.
- Not done here: wiring into the editor (11k); type names after `::` and `CAST(x AS`; column definitions in `CREATE TABLE`; `DDL` object names beyond tables; completion inside `COPY`/`DO` bodies.
- Measured: p95 11 ms in a release build on the 10k-table fixture over eight positions, including a prefix scan of every table and function (`completion_is_fast_on_the_large_model`; the test's debug-build bound is loose, the hard gate is 11m). The editor was never driven; every case is a function-level fixture.
