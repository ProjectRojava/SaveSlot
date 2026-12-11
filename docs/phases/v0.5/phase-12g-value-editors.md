# Phase 12g: Value editors (GR-8)

| | |
|---|---|
| **Parent** | [Phase 12](phase-12-grid-pro.md) §12.7 |
| **Depends on** | 12b |
| **Unblocks** | none |
| **Size** | L |

## Work

- [ ] Shared `ValueEditor` dialog or side panel, chosen by type.
- [ ] JSON (pretty, validate, format, path breadcrumb); XML (pretty, well-formedness); long text (wrap, line count).
- [ ] Binary: hex dump with offsets, image preview for PNG/JPEG/GIF/WebP magic bytes, save to file, load from file.
- [ ] Arrays: element list editor (add, remove, reorder); date/time picker plus text; enum dropdown from the model's labels; boolean toggle.
- [ ] Editors write text back into the `ChangeSet` (design §10); the server still validates through casts.

## Tests

- Unit: JSON/XML formatting, hex dump, magic-byte detection, array literal round trip.
- UI: each editor writes the expected text into the change set.

## Implementation notes

- Core: `saveslot-core::value_edit` (ADR-041): `editor_kind`, `json_path_at`, `xml_check`/`xml_pretty` (`XmlError` with line and column), `bytes_of`/`bytes_text`, `image_kind`, `array_elements`/`array_literal`, `with_date`. Unit tests and property tests (array literals and binary text round-trip; arbitrary text never panics the JSON path or XML code).
- Driver: catalog query `EnumLabels` (`pg_enum`, also used on CockroachDB) and `SessionHandle::enum_labels`; conformance test `enum_labels.rs` on PostgreSQL, CockroachDB and SQLite. The data tab reads labels once for column types with oid ≥ 16384.
- App: `value_editor.rs` (`ValueEditor`) replaces the editable inspector, which is read-only again. Enter opens it for JSON, XML, binary and enum columns and long or multi-line values; Shift+Enter opens it on any cell (new grid binding). Line and character counts are kept up to date on change, not in render; the JSON path is recomputed only when the caret or length changes.
- Tests: UI `typed_editors_write_the_expected_text` (enum, array, date, boolean on PostgreSQL and CockroachDB, applied and read back), `the_json_editor_round_trips_5mb_and_bytea_images_preview` (acceptance: a 5.1 MB jsonb value formatted, saved and applied leaves the same `md5`; a PNG in bytea is detected for preview; XML formatted; bytes replaced), `sqlite_blobs_and_text_use_their_editors`.
- Not verified: the dialog has not been seen in a real window. The tests call the editor's methods rather than clicking its buttons; the calendar, the file dialogs and the actual image rendering (GPUI decoding the bytes) were not exercised.

## Acceptance

Criterion 4: the JSON editor round-trips a 5 MB jsonb value; image preview shows a PNG stored in bytea.
