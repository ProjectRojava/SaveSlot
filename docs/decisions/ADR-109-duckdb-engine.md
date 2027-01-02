# ADR-109: DuckDB engine: threads, file lock, extensions, values and identity

- **Status:** Accepted (v0.11, Phase 19). Builds on ADR-017 and ADR-018. Evidence: [spikes S27 and S28](spikes.md), [all results](../../spikes/duckdb/RESULTS.md).

## Context

DuckDB is embedded, like SQLite, so ADR-018 is the model. The spike found four places where copying it would lose data, let another program into an open file, or download code. Measured with `duckdb` 1.20001.0 (DuckDB 2.0.1) on macOS arm64 only.

## Decision

### Build
1. DuckDB is compiled from the source in the crate (`bundled`, `json`, `parquet`, `bundled-icu`, no default features), pinned exactly, behind a `duckdb` feature that is on by default. It adds about 50 MB to the program (17 MB compressed) and about 2.5 minutes to a clean release build on an M5.

### Threads and the file
2. Each session is one OS thread that owns one connection (`saveslot-duckdb::Engine`) and serves the same commands as SQLite. Cancel is DuckDB's interrupt, reported as `57014`. A statement timeout uses the same interrupt, because DuckDB has no such setting: a thread interrupts from the deadline on, again every 20 ms until the statement is over, since an interrupt between two of SaveSlot's queries is lost.
3. **One open database per file in the process**, kept in a registry; sessions are connections cloned from it. Opening a file a second time and closing it drops DuckDB's lock, and another program could then write to a file we have open. For the same reason SaveSlot never opens or reads that file itself while it is connected, and **refuses a statement that names it** (`55006`): any quoted text that is the path of a database DuckDB has open in the process, attached ones included, however it is spelled or linked, or a pattern that takes such a file in. `ATTACH` is left to DuckDB, which opens no file twice. Only the statement's text and the values bound to it are checked: a path put together while it runs, SQL inside `query('…')`, the scripts of `IMPORT DATABASE` and a link inside a folder a pattern matches all get past. A bare `*` or `**` is not matched against the working folder, being far more often a value. If the session cannot be asked what is open, the statement does not run.
4. Open modes: read and write (the file must exist), read only, create, in memory. An in-memory database lives until its last session closes. **Every read-only session runs each statement in a `READ ONLY` transaction**, which DuckDB enforces for every database, also one the session attaches itself. It refuses `IMPORT DATABASE`, which runs a script that could end that transaction.

   DuckDB runs every statement of a text it is given, so SaveSlot takes one at a time and divides the text by the rules of DuckDB's own tokenizer, ported to `saveslot_core::duckdb`. A test compares the two on generated texts; a new DuckDB version must pass it.
5. A file held by another program is refused with that program's name. The message suggests read-only only when DuckDB says that would work: it does not when the other program writes, and on Windows it never says so.

### Extensions
6. **DuckDB never downloads or loads code.** Turning off automatic install is not enough. When a database is created SaveSlot also turns off external access with local folders allowed, points the extension repositories at a folder that does not exist, and locks these settings; other settings stay changeable. Only what is built in is available: JSON, Parquet, ICU. `INSTALL` and `LOAD` are also refused by name, for a clear message.

### Values
7. Values travel as text (ADR-003), and **DuckDB makes the text**. `DESCRIBE` names a query's columns without running it, then every column is asked for as `VARCHAR` by position, which keeps equal names apart. `BLOB` is `\x` hex, as on the other engines. A change with `RETURNING` runs as a named query and is read whole, so that a row limit never stops the change. Statements that cannot be wrapped (`EXPLAIN`, `CALL`, `PRAGMA`, `EXECUTE`, a `WITH` that changes data inside) show simple values that SaveSlot writes as DuckDB does, floats by asking DuckDB, and refuse nested ones before they run.
8. **Columns whose type contains `UNION` or `VARIANT` are read-only**, with the reason shown. Their text does not say which type a value has, so writing it back would change it.

The value editor asks DuckDB to cast a typed list, array, struct or map, with the same cast that applies it, before it becomes a pending change; cells of those types are edited only there. Pasted and filled values skip the check and are refused at apply, which rolls back. The text is stored as typed, so DuckDB's own conversions (a missing struct field is NULL, `1.5` rounds in an integer list) show after the apply.

### Transactions and edits
9. The transaction state comes from `txid_current()`, because the driver's `is_autocommit()` is always true.
10. After an error, `COMMIT` reports success and saves nothing. SaveSlot runs `ROLLBACK` instead and reports that.
11. Edits run in one transaction and compare values as everywhere else. Changed rows are counted by the driver, never with `RETURNING`, which fails falsely on a table that a foreign key points to.
12. A write conflict is `40001`: roll back and run the whole plan again, a bounded number of times. A duplicate key found at `COMMIT` is `23505` and is not retried. DuckDB runs in this process, so a refused `COMMIT` is a failure, never an ambiguous commit.
13. **Row identity is the primary key, or a unique constraint on `NOT NULL` columns. Any other table is read-only**, with the reason shown.
14. DuckDB's error types map to SQLSTATEs as in ADR-018, with DuckDB's type in the detail.
15. **Nothing else commits while an apply runs.** DuckDB lets a `DELETE` remove a row that another session changed and committed after the transaction began, and lets an `UPDATE` go through on a row another deleted, so the optimistic checks alone would lose a change. Every writer is a session in this process, so one gate holds them: an apply has it alone, and a statement that can commit (anything but a query) shares it. Each side waits up to 10 seconds and then says so. The gate is let go between retries.

### Explorer
16. The model is read from DuckDB's `duckdb_*` catalog functions, for the session's current database. A schema's tables are read in one pass: each call goes through the whole catalog, so asking table by table took 15 s for 1,000 tables against 56 ms. Temporary objects are not listed.
17. **The change detector is a digest of everything the model shows**, because DuckDB keeps no version of its catalog. It leaves out row counts and where a sequence has got to.
18. A macro's source is rebuilt, without `OR REPLACE` and with a comment: DuckDB does not report default values of parameters.

### Loading
19. **A batch is appended as text to a temporary table, then inserted with a cast per column**, the cast an edit uses. The appender casts text into most types, nested ones included, but not into `INTERVAL`.
20. **A load is all or nothing.** There are no savepoints, so "skip bad rows" is refused. After a refusal the batch is staged again in a new transaction to find the first value its column does not take; a constraint is reported with DuckDB's message and no row number.
21. Setup and finish statements pass the same checks as typed ones, and each commit takes the gate of §15. A new table's `DROP`, `CREATE` and rows are one transaction.
22. **A new number column is `DECIMAL(38,10)`** (a bare `numeric` is `DECIMAL(18,3)`), and a load that creates its table refuses a value that type would round.

## Rejected

- **A prebuilt `libduckdb`** (the crate's default): it is downloaded while building, and it is one more file to ship and sign. It would build faster; that was not measured.
- **`rowid` as identity:** it changes when a list value is updated and when the file is reopened, so an edit could reach another row. Comparing every column as well would help, but it needs a proof that ids are not reused.
- **Appending straight into the table:** it has no cast for `INTERVAL` and could not give a blob its bytes from `\x` text.
- **`DOUBLE` or `VARCHAR` for a new number column:** one rounds long numbers, the other loads numbers as text.
- **Making the text in Rust:** it would have to copy DuckDB's quoting of nested values exactly.
- **Retrying nothing,** as for SQLite: conflicts are ordinary with two sessions, and the rollback was shown to be clean.

## Consequences

- Many DuckDB tables have no key, so people will meet read-only tables. The message says how to add one.
- Changing a list value in a table that another table refers to fails with a false foreign key error. SaveSlot cannot avoid it; it shows the error, and the user docs explain it.
- Remote files (`https://`, `s3://`) do not work.
- **A statement can drop the lock.** Reading the database file as data (`read_csv`, `read_blob`, `read_json`, `read_parquet` on it) closes a second handle, so another program can then write to a file SaveSlot has open. Seen on macOS, also in a read-only session. `COPY … TO` the file is refused by DuckDB. See §3 for what SaveSlot refuses; what gets past it is still a risk.
- While an edit is applied, a change in another tab waits, and an apply waits for one that is running.
- A change another session has not committed yet is not protected: an apply can delete the row, and that session's `COMMIT` then succeeds with its change gone. DuckDB does this between any two sessions.
- A bound parameter inside arithmetic needs a cast (`CAST($1 AS INTEGER) + 1`): DuckDB does not infer its type from the expression.
- The explorer shows no table sizes and, until Phase 19's schema tools, not what a view or sequence is used by. Foreign keys are shown.
- With no savepoints, a script that continues after errors is refused as one transaction.
- A file from a newer DuckDB is refused. DuckDB gives its storage version, not its release, so the message says that a newer DuckDB wrote it, not which one.
- The spike's folder rule was tried only on macOS. On Windows every drive has to be allowed; the extension and lock tests run on all three platforms and decide.
- Still open: size and build time on Linux and Windows, CI time, and `cargo deny`. The first CI run with the dependency answers them. If CI becomes too slow, reconsider the prebuilt library for CI only.
