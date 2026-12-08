# ADR-032: Design system: tokens, chrome in the title bar, icon toolbars, one control radius

- **Status:** Accepted (v0.4 UI rework). Supersedes the square-corner rule of ADR-014; the rest of ADR-014 and ADR-015 (catalogue, pastel built-ins, classic schemes) stands. Refines decision 5 of ADR-031 (the hints switch moved into a menu).

## Context

By the end of Phase 11 every screen picked its own paddings (`p_2`, `p_3`, `p_6`), heights (30, 36, 56 px) and text sizes (11, 12, 13, 16 px). Toolbars were rows of text buttons (the query toolbar had about twelve: *Run all*, *Tx: Auto*, the isolation level, *Max rows: 500*, *Hints: on*, *Stop on error*, one button per savepoint…), `primary` buttons were used both for the main action and for "this one is selected", there was one tooltip in the whole app, the workspace had two stacked header rows, and the connection screen still showed the Phase 0 *Async demo* button. The app should look and behave like a professional desktop database tool (DataGrip, TablePlus, Postico): dense, calm, consistent, discoverable.

## Decision

1. **Shared tokens and builders in `saveslot-app/src/ui.rs`.** Spacing is a 4 px grid (`space::XS…XL` = 4/8/12/16/24 px). Type is a five-step scale in rems (`text::XS…XL` = 11/12/13/15/18 px at 100 %), so the interface-scale setting applies. Fixed chrome heights: toolbar 38 px, tab strip 32 px, footer/status 26 px. Screens use the builders (`toolbar`, `separator`, `spacer`, `icon_button`, `action_button`, `badge`, `count`, `caption`, `empty_state`, `shortcut_hint`, `strip_tab`) instead of local values.
2. **Base interface font 14 px** (was gpui-component's 16 px), the density of desktop IDEs. `theme::BASE_FONT_PX` is the 100 % size of the scale setting; the editor's own font setting is unchanged.
3. **One control radius: 4 px** on buttons, inputs, popovers and badges, forced after every theme load as the square rule was, so a theme file still cannot change it. Panels, the grid and the window stay square.
4. **Button roles.** `primary` only for the one main action of a screen or dialog (Run, Connect, Review & apply, Save). On the connection screen that is **Connect** in the selected connection's panel; **New connection** is primary only in the empty state, where there is nothing to connect to. A selected choice (sub-view, toggle, picked theme, export format) is a ghost button with the *selected* style. Destructive confirmations keep `danger`. Dialog and form footers put secondary actions left and the primary one last on the right.
5. **Icon buttons always carry a tooltip**, and the tooltip shows the shortcut when the button has an action (`action_button` uses `tooltip_with_action`). Icons come from the full Lucide set bundled with GPUI Kit (`gpui_kit::assets::IconName`).
6. **Workspace chrome lives in the title bar.** Connected, the title bar shows the connection (environment dot, name, environment and read-only badges), the database picker, and icon buttons for Search everywhere, New query, Shortcuts, Light/Dark, Settings and Disconnect. The connection screen's title bar keeps the app-wide buttons. Buttons in the title bar take the press, so the bar still drags and double-click-maximises elsewhere.
7. **The query toolbar is grouped**: run group (Run, Run all, Cancel) · database and schema · a *Transaction* menu (mode and isolation) · Commit / Roll back / savepoints only while a transaction is open · then the running state and, on the right, *Run options* (rows to fetch, stop on error, hints), Format and History. Rarely changed settings sit in menus, not on the toolbar.
8. **Strips are underlined tabs**: the result tabs with Output / Problems / Structure (with counts), and a table's Data / Structure / DDL / Info, all use `strip_tab`: icon, label, accent underline when selected.
9. **Every empty area says what to do**: an icon, a headline, one sentence, the primary action and, where useful, the shortcuts (no connections, no search match, no tab open, no problems, no statements).
10. **The environment colour frames the work**: a stripe on each connection row (and the engine tile of the details panel), a dot and badge in the title bar, and the top edge of the status bar. Untagged connections show nothing instead of the word "none".
11. **New UI text goes through Fluent** (`locales/en-US.ftl`); the key test now scans sub-modules too.

## Consequences

- Smaller default text: users who preferred the old size set the interface scale to 115 %.
- Theme files can still change every colour, font and shadow, but not the radius.
- Some actions moved from visible buttons into menus (transaction mode, isolation, row limit, stop on error, hints) and from text buttons to icons with tooltips; the user docs say where they are now.
- The Phase 0 async demo (button, action, `AppState::demo_session`) is gone.
- Older screens that were not reworked in this pass (export dialog body, services window, review dialog body) use the same button roles but not yet the toolbar builders.
