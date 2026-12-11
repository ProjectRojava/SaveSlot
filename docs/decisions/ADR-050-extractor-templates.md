# ADR-050: User extractors are MiniJinja templates with header, row and footer macros, run in a sandbox

- **Status:** Accepted (Phase 13a). Checked with `spikes/template` (MiniJinja 3.1.0).

## Context

IO-2 lets users write their own export formats (a PHP array, a Python list of dicts, a wiki table) and use them from Export and Copy as. DataGrip runs Groovy and JavaScript; SaveSlot must not run arbitrary code from a file in the config folder. The format must stream: a 1M-row export may not build its output in memory (acceptance criterion 3). The template context becomes a stable API from v0.10.

## Decision

1. **MiniJinja** (Jinja2 syntax, pure Rust, MIT/Apache-2.0, no default network or file access). Only these features are enabled: `builtins`, `macros`, `multi_template`, `fuel`, `json`, `serde`, `std_collections` and `speedups`.
2. **A template defines three macros:** `header()`, `row(row)` and `footer()`. A missing macro writes nothing.
   - SaveSlot renders the template once with the column context, keeping its state (`render_captured`).
   - It then calls `header` once, `row` for each row, and `footer` once, writing each result straight to the output.
   - Block-based templates cannot stream in MiniJinja 3.1: blocks read the state's fixed context, and there is no per-call state.
   - The check streamed 1M rows × 3 columns as a Python list of dicts in 1.75 s, with 4 MB peak RSS for 62 MB of output.
3. **Context** (stable from v0.10):
   - `columns`: a list of `{name, type, category, nullable}`;
   - `row`: the row's values, as typed values where the category is known (numbers, booleans, NULL as `none`), otherwise text;
   - `row_index`;
   - `source`: `{kind, name, dialect}`.

   **Helpers:** `quote_ident`, `quote_literal` (target dialect), `json`, `csv_escape`, `xml_escape`, `md_escape`, `format_number` and `format_date`. Each is a Rust function over core's quoting and formatting, so templates cannot get escaping wrong in ways the built-ins avoid.
4. **Sandbox.**
   - **No loader is installed,** so `include`, `import` and `extends` fail (`TemplateNotFound`); there is no file, network or environment access.
   - **Fuel bounds work, per batch.** Fuel adds up over a captured state (about 66 units per 3-column row in the check), so one budget cannot cover a stream of unknown length. Each batch of 5,000 rows therefore gets a fresh captured state with a fuel budget of 10,000 units per row; header and footer get their own. A runaway loop fails with `OutOfFuel` within one batch.
   - **Recursion** is limited by MiniJinja's own depth limit (checked: endless macro recursion fails cleanly).
   - **Output** goes through a capped writer. A single macro call may write at most 16 MB, and Copy as stops at the clipboard limit.
5. **Errors** name the template file and line. MiniJinja reports both for syntax and runtime errors, and the editor tab marks the line.

### Amendment (Phase 13d)

Implementation details that differ from or add to the decision above:

- **One environment per batch.** A captured state borrows its environment, so each batch of 5,000 rows compiles the template into a fresh environment instead of sharing one for the whole export. Compiling is cheap next to rendering 5,000 rows.
- **`row_index` is a macro argument,** not a context variable: the context is fixed when the state is captured, so it cannot change per row. A template asks for it by declaring `row(row, row_index)`; `row(row)` still works.
- **Booleans print as `true`/`false`** and `none` as nothing (MiniJinja prints `True` and `none`), through a custom formatter, because the formats templates write (SQL, JSON, wiki tables) spell them that way.
- **Exact decimals stay text** in `row`, so no digit is lost; `format_number` works on the text.
- **The 16 MB cap per macro call** is enforced by the formatter as it writes (so `{{ 'x' * 1000000 }}` in a loop stops early) and checked again on the call's result. Literal template text between tags is not counted while it is written; a flood of literal text is bounded only by fuel and then by the check after the call.
- **`{% set extension = "…" %}`** at the top level names the export file's extension (`txt` by default).
- **Files** are `extractors/<name>.jinja` in the config folder, at most 256 KB, read again whenever a list is shown (no file watcher). Five examples are built in; a file with an example's name replaces it.

## Consequences

- Templates are text-only output. Binary formats (Excel, Parquet) stay built in.
- Macros are less familiar than blocks to some Jinja users. The shipped examples and `docs/user/extractors.md` show the shape, and a template without the three macros is rejected with that hint.
- The fuel budget per row is a guess sized well above real templates. A template that legitimately needs more fails with a message naming the limit; raising it is a one-line change.
- `json` and `serde` pull `serde_json` into the build, which SaveSlot already has.
