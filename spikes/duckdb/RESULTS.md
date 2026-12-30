# ADR-109 DuckDB spike (S27, S28): what `duckdb` 1.20001.0 (DuckDB 2.0.1) does

Run with `spikes/duckdb/run.sh` (all six probes, a few seconds after the build) on 2026-12-30: macOS arm64, Apple M5 (10 cores), Rust release build. The probes run offline with an empty home folder; `stream` is the exception, because it reads its memory use from `ps`. Features: `bundled`, `json`, `parquet`, `bundled-icu`.

## S27: the crate

| Question | Result |
|---|---|
| Clean release build | 2 min 33 s, 1,313 s of processor time, for the spike with its 102 crates |
| Rebuild after a change in our code | 1.3 s: DuckDB is not compiled again |
| Stripped program with little but DuckDB in it | 49.9 MB; 17.4 MB after `gzip -9` |
| Interrupt from another thread | **PASS.** Asked for after 300 ms, ended after 311 ms. An interrupt with nothing running does no harm |
| Streaming | **PASS.** 20 M rows as text: first batch after 14 ms, memory 26 → 42 MB. Control, not streamed: 42 → 1,016 MB |
| Arrow output | **PASS.** `stream_arrow`; the crate asks for `arrow ^60`, the major version SaveSlot has |
| Asking DuckDB for text | **PASS.** `SELECT #1::VARCHAR, … FROM (…)` works for `SELECT`, `WITH`, `FROM`, `VALUES`, `TABLE`, `SHOW`, `SUMMARIZE` and `PIVOT`, keeps duplicate names apart and kept 5 M sorted rows in order. `… RETURNING` works through a `WITH`. `EXPLAIN` cannot be wrapped |
| Licences | **PASS by hand**, macOS tree only: every crate's licence is allowed by `deny.toml`, all from crates.io |

**Not measured: Linux and Windows (MSVC)** build time and size, CI time, the size SaveSlot itself gains, and linking a prebuilt `libduckdb`. No container runtime was running here, and a CI run needs a pushed branch. **`cargo deny` was not run** (not installed here), so advisories are unchecked; CI runs it when the dependency lands. It does not see the licences of the C++ libraries inside DuckDB's source.

## S28: values

| Question | Result |
|---|---|
| `value → text → value`, 30 scalar types | **PASS**, 34 edge values: smallest and largest integers, `HUGEINT`, `UHUGEINT`, `BIGNUM`, `DECIMAL(38,10)`, `-0.0`, `nan`, infinities, BC dates, nanoseconds, `ENUM`, `BIT`, `UUID`, `JSON`, `GEOMETRY` |
| `TIMESTAMPTZ` in the hour a clock change repeats | **PASS**: the offset is in the text |
| Generated text, `LIST`, `ARRAY`, `STRUCT`, `MAP`, nested in each other | **PASS**, 10,000 values per type with quotes, backslashes, brackets, line breaks, `NULL` and `'NULL'`, empty text |
| `BLOB` | **PASS** as `\x` hex through `hex`/`unhex`; `BLOB[]` through its own text |
| **`UNION`** | **FAIL.** The text does not name the member: number `1` comes back as text `1`. 5,033 of 10,000 values changed member. The same inside a list |
| **`VARIANT`** | **FAIL.** Every value comes back as text |
| `NULL` order | Last, for `ASC` and for `DESC` |

## S28: identity, transactions, constraints

| Question | Result |
|---|---|
| `rowid` | **Not an identity.** Changes when a list value is updated, and for every later row when the file is reopened after deletes |
| Transaction state | `is_autocommit()` is always `true`. `txid_current()` repeats inside a transaction and changes outside one |
| Any error in a transaction | Aborts it, a misspelt table name included. **`COMMIT` then reports success and saves nothing** |
| Write conflict | The second writer fails at its `UPDATE` ("Conflict on tuple deletion!"). After `ROLLBACK` none of its work is left, and the same edit then succeeds |
| Two sessions insert the same key | The second fails at **`COMMIT`**, with a duplicate key error; the session is usable at once |
| Unique values in one transaction | Updating twice, changing a key, delete and insert of the same key, a swap through a third value, a swap in one statement: all **PASS**. No false duplicate |
| Table that a foreign key points to | `UPDATE` **PASS**; `UPDATE … RETURNING` **FAIL** and updating a list **FAIL**, both with a false foreign key error |
| `SAVEPOINT` | Does not exist |
| Several statements in one `prepare` | All but the last run |

## Files and extensions

| Question | Result |
|---|---|
| Another program opens a file we write to | Refused, for reading too. The message names the program and its process |
| Another program opens a file we read | Reading works, writing is refused. Only here does the message add that read-only would work |
| We close one of several cloned connections, or read the file's metadata | The lock stays |
| **We open the file a second time and close it, or read it with `std::fs::read`** | **The lock is gone**; another program can write to the file we have open |
| Not a DuckDB file | "… exists, but it is not a valid DuckDB database file!" |
| File from a newer DuckDB (a header edited to a higher storage version) | "Trying to read a database file with storage version number 1018, but we can only read storage versions between 64 and 69." It gives the storage version, not the DuckDB version |
| Automatic install and load off | **Not enough.** `INSTALL` still goes to the network, and `SET` turns automatic install on again |
| The full lock-down (ADR-109) | **PASS.** `INSTALL`, `INSTALL … FROM '<url>'`, `LOAD`, URLs and turning settings back on are all refused, in every session, and nothing is written to the home folder. Local CSV and Parquet files, `ATTACH`, `SET threads` and `SET TimeZone` still work |

An earlier trial with the network on did download and load `httpfs` with automatic install off, which is how this was found.
