# ADR-021: Search and navigation

- **Status:** Accepted. Part of Phase 10 (10.8). Builds on ADR-019 and ADR-020.

## Context
Finding an object in a database with tens of thousands of them must not need the tree. Searching the
bodies of views and routines is needed too, and every command should be reachable from the keyboard.

## Decision
- **The index is a pure function of the loaded models.** `saveslot_model::SearchIndex` flattens every
  object of every loaded database once (when the palette opens) and ranks by tiers: exact, prefix, word
  prefix, word-segment chain, substring, letters in order. Favorites and recently opened objects get a bonus on top. It is unit-tested in `saveslot-model`; the palette holds no matching logic of its own.
- **Source search is an in-memory line scan** over the source text already in the model (no FTS table).
  Measured on the synthetic large model it is fast enough to run per keystroke on a background-free path;
  the S12 choice (blobs per schema) keeps one copy of the text in memory, so a second index would only
  duplicate it. Objects without stored source are counted and reported, never silently skipped.
- **Actions and settings use the same fuzzy matcher** over the keymap table (`keymap::action_entries`) and
  the settings dialog's row table (`settings_view::SETTINGS`, stored settings only). Choosing an action dispatches it by name, so the palette cannot offer anything that
  has no shortcut-list entry. Developer demos and the palette's own keys are not offered.
- **Back / forward is a history of tab ids** (`saveslot_core::History`, bounded to 100): closed tabs are
  skipped and removed, visiting after going back truncates the forward part. Every tab activation goes
  through one `Workspace::set_active`, so no path can forget to record it.
- **Shift Shift** is detected from modifier changes (two presses of Shift alone within 400 ms); any other
  modifier resets it, so Shift-typing in an editor does not trigger it.

## Consequences
- The palette reads models that are loaded; databases never opened are not searched until opened.
- A new action appears in Find action by being added to the keymap table, with no second list.
