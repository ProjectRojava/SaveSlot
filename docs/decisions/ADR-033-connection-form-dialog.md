# ADR-033: The connection form is a tabbed dialog with a close guard

- **Status:** Accepted (v0.4 UI rework). Refines ADR-032: the details panel beside the list stays; the form no longer takes its place.

## Context

Since Phase 1 the connection form replaced the details panel beside the list: one 420 px column holding the engine select, the URL box and every setting the profile has — General, Server, TLS, Route and Session, about twenty fields and two editors — under all-caps section labels, with Save / Test / Cancel at the very end of the scroll. Adding a first connection showed the form squeezed against the right edge next to an empty, centred welcome screen. Port took a full-width row, the environment colour was a drop-down of words, the default TLS mode carried a red warning, validation errors and test results appeared at the bottom of a long scroll where they were easy to miss, and Cancel or Esc threw typed values away without asking.

## Decision

1. **The form opens in a modal dialog** (`window.open_dialog`, 680 px wide) for both New connection and Edit. The details panel always shows the selected connection; nothing beside the list moves while editing. The dialog title says what is edited (*New connection*, *Edit “Reports”*).
2. **What you connect to comes first**, as two cards — *Server* (PostgreSQL or CockroachDB, detected on connect) and *SQLite file* — instead of a select. The URL paste box follows for servers.
3. **Settings are on tabs**: *Connection* (name, host + port, database + user, sign-in, then folder, environment and read-only under *Organise*), *Security* (TLS mode and certificates), *Proxy*, *Session*. Which tabs exist follows the engine's capabilities (`NETWORK`); switching to a file falls back from a tab it lacks. Fields that belong together share a row. A dot on a tab marks settings beyond a new connection's defaults (`FormValues::customised`, unit-tested), so nothing set there is hidden. The tab body has a fixed height so switching tabs does not resize the dialog.
4. **The footer is always visible**: validation error, test result (icon, message, details) and the buttons — *Test connection* left, *Cancel* and the primary *Save* right (ADR-032 button roles). It is the dialog's own footer, which stays pinned while the dialog body scrolls when the window is too short for it.
5. **Closing asks when there are unsaved edits.** Esc, the close button and a click outside go through the dialog's `on_cancel`, which can veto; the form's Cancel button takes the same path. If the values differ from what the form opened with (`ConnectionForm::is_dirty`, comparing the read-back values, not the profile, so nothing counts as changed at first), an alert offers *Keep editing* or *Discard*. Discard closes both dialogs.
6. **Enter** in a text field stays with the field (the URL box applies a URL); on a button or switch it reaches the dialog's `Confirm`, which saves. The form is not under the manager's key context any more, so its Enter cannot reach `Connect` — the guard the form used to install is gone, and the existing UI test still covers it.
7. **An unnamed server connection is named after its host**, as a pasted URL and an unnamed SQLite file already were, so *Name* is optional.
8. **Deleting** names the connection and its address or file, says the saved password goes too and the database is untouched, and uses a `danger` confirm button.
9. **A pasted URL stays visible, coloured by part**, in place of the paste box (one row, so the form does not grow; its **×** brings the empty box back, focused). The fields it filled carry a dot in the same colour beside their label while they still hold what the URL put there, so the reader can match each part to its field. Labels and borders stay neutral: coloured borders read as validation states (green fine, pink wrong), which they are not. Splitting is textual and lives in `saveslot_core::url_segments` (property-tested to join back to the input); parsing stays in `ConnectionProfile::from_url`. The password is masked with a fixed-length placeholder before it is kept, so neither it nor its length reaches the screen. Colours come from the theme's chart palette (TLS uses `info`); scheme, punctuation and other parameters stay muted because no field shows them.
10. All new form text goes through Fluent (ADR-032 §11); the environment is a row of coloured chips using the same colours as the list.

## Consequences

- The list and details stay visible but inert behind the dialog; to look something up in another connection while editing, close the form first.
- Settings outside the Connection tab are one click further away; the tab dots and the always-visible footer error make up for not seeing them.
- `FormValues` no longer goes through engine and colour name strings (`ENGINE_CHOICES`, `COLOR_CHOICES` are gone); the form holds `EngineKind` and `EnvTag` directly.
- The form's own UI tests drive the real dialog: Esc on an untouched form, the discard prompt with real keystrokes, the tab fallback, and editing in place.
