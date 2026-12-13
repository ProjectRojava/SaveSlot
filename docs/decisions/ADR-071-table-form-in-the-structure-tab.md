# ADR-071: Changing a table in its Structure tab

- **Status:** Accepted (v0.7, after Phase 14g).

## Decision

1. **"Modify table…" opens in the table's tab**, wherever it is chosen (the explorer or the Structure view's button): the Structure view is replaced by the table form of Phase 14g, which then has the whole tab instead of a fixed-size dialog. **New table…** stays a dialog: there is no tab for a table that does not exist yet.
2. **One form, two hosts.** The form does not close itself; it reports `Done` or `Closed` and its host (the dialog or the Structure tab) closes it. Its preview, the check against the server before Execute, confirmations, read-only refusal and history are unchanged.
3. **Nothing runs until Execute**, as in the dialog. Editing in place does not mean applying as you type.
4. **The form is kept apart from the loaded description**, so reloading the structure never discards it. Asking for "Modify table…" again shows the form already open with its edits. After Execute the form closes and the structure is read again.
5. **Unsaved edits are guarded like uncompiled routines**: the form counts as having edits when it would run statements, or cannot make them because a field is half typed. Closing the tab, Cancel, disconnecting and quitting ask first.
6. **Data edits are checked twice.** The form does not open while data edits wait to be applied (as before), and, because the Data view of the same tab stays usable while the form is open, Execute refuses while any wait.
7. **A rename opens the table again under its new name** (Structure view); the old name's tab closes, as after any rename.

## Consequences

While the form is open the read-only Structure view is not shown; the DDL view of the same tab still shows the current definition. A table dropped elsewhere while its form is open closes the tab and the form's edits with it, as for any tab of a dropped object.
