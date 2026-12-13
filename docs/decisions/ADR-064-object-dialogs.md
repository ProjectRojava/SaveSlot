# ADR-064: Object dialogs edit the model, not SQL

- **Status:** Accepted (Phase 14k).

## Context

Phase 14 needs create and modify dialogs for many kinds of object. Writing SQL per dialog would give a second set of generators beside the ones the schema diff uses.

## Decision

1. **A dialog is a form over `ObjectDraft`.** The draft copies the schema that was read, edits the object in the copy, and writes the difference with the same `diff` and `script` as everything else. What is shown is what runs. Roles are not in the object model and have their own small writer (`RoleDraft`), which has no password field.
2. **Stale forms are refused.** Before running, the object is read again; if it differs from what filled the form, nothing runs. Unlike the table dialog there is no rebase: these forms are short.
3. **`CREATE INDEX CONCURRENTLY` is `Placement::Alone`.** The runner runs it with no transaction and the dialog says that a failure can leave an invalid index.
4. **A view's columns are read with `SELECT * FROM (<query>) AS saveslot_t LIMIT 0`,** only for text that is exactly one query.
5. **What a server offers is a capability** (`USER_TYPES`, `DOMAINS_AND_EXTENSIONS`, `CONCURRENT_INDEX`, `TABLE_STORAGE`, `ROW_SECURITY`), so the UI never asks which engine it is. The set outgrew 32 bits and is now 64.
6. **Partitioning is chosen when a table is made.** Later only partitions are added (as new objects with a parent and a bound); no engine repartitions in place.

## Consequences

- Objects cannot be renamed in these dialogs; a rename needs its own statement, which a console has.
- A change the generator cannot make is an error in the preview, not a partial script.
