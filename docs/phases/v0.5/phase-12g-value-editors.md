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

## Acceptance

Criterion 4: the JSON editor round-trips a 5 MB jsonb value; image preview shows a PNG stored in bytea.
