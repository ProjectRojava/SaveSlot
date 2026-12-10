# ADR-041: Value editors are chosen by type, edit text, and read enum labels on demand

- **Status:** Accepted (Phase 12g). Builds on ADR-003 (values travel as text), ADR-009 (table descriptions), ADR-034 (typed values behind text cells).

## Context

Phase 12g replaces the editable inspector (a text box with Format JSON) with editors that suit the column's type: JSON and XML tools, a hex view with image preview for binary values, an element list for arrays, a calendar for dates, a dropdown for enums and true/false/NULL for booleans.

Three questions needed an answer:

1. **What an editor produces.** Values travel as text (ADR-003) and edits are buffered as `CellInput` in the change set, applied with `$n::text::<type>` casts.
2. **Where enum labels come from.** The object model (ADR-019) stores a type as a generic body with its name; it has no enum labels, and it may not be loaded when a data tab opens (the explorer loads it per database).
3. **How much the client checks.** The server is the authority on whether text is a valid `jsonb`, `xml`, `date` or array.

## Decision

- **Choice by type, in core:** `saveslot_core::value_edit::editor_kind(class, category, type name, enum labels, value)` picks the editor. Arrays the list cannot show (several dimensions, explicit bounds) and binary text that is not `\x` hex fall back to the text editor, so every value can still be edited.
- **Editors write text:** each editor produces a `CellInput` (`Value(text)` or `Null`) through the same path as an inline edit. Binary values are written as `\x` + lowercase hex, which PostgreSQL `bytea`, CockroachDB `BYTES` and SQLite BLOB columns (through the SQLite engine's `\x` handling) all accept. Array elements are quoted only when needed (empty, `NULL`, separators, quotes, backslashes or white space). Pretty-printed JSON is stored as typed: `jsonb` normalises it, `json` keeps the formatting the user chose.
- **Client checks advise, the server decides:** JSON is checked with the existing parser, XML with a small checker of nesting and root elements (no DTDs or entities). A check that passes is reported as "looks valid"; the cast when the change is applied is the real validation, and its error names the cell as before.
- **Enum labels on demand:** a new catalog query `EnumLabels` (`pg_enum` by type oid, ordered by `enumsortorder`; CockroachDB serves `pg_enum` too, so there is no override) behind `SessionHandle::enum_labels(oid)`. A data tab reads labels once, when it opens, for each distinct column type oid of 16384 or more (PostgreSQL's first user oid; CockroachDB's user types are numbered higher), so built-in types cost no query. SQLite has no enums and returns none.
- **Which key opens what:** Enter opens the value editor for JSON, XML, binary and enum columns and for long or multi-line values; dates and arrays edit in the cell on Enter, since most edits there are small. Shift+Enter opens the value editor on any cell (and carries over text typed in the cell editor). Enter on a boolean still toggles.
- **File and image I/O off the main thread:** loading and saving files run on the background executor; the image preview decodes the bytes in GPUI's image cache. The hex view shows the first 64 KiB.

## Consequences

- Labels added with `ALTER TYPE … ADD VALUE` after a tab opened appear when the tab is reopened; a value outside the list can still be typed in the text editor via Shift+Enter on a text column, and the server rejects unknown labels.
- The model stays free of enum labels; if a later phase needs them offline, the same query can fill the model.
- The old editable inspector is gone; the inspector is read-only again.
