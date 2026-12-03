# ADR-002: UI framework: GPUI + GPUI Kit

- **Status:** Accepted (Phase 0). Spike S6 performance numbers and S8 are partly outstanding; see "Open items".

## Decision

Use **GPUI** through **GPUI Kit**. Reasoning is in [design §5.4](../design.md#54-why-gpui--gpui-kit).

### Crate and versions

- Depend on the single facade crate **`gpui-kit`**, pinned exactly: `gpui-kit = "=0.12.0"`.
- `gpui-component` (0.12.0) is the *same* component layer re-exported as `gpui_kit::component`; it is a transitive
  dependency only. **Never list both** (and never list `gpui`/`gpui-pre` directly).
- GPUI itself comes from crates.io as **`gpui-pre` 0.3.15** (snapshot of `zed@a36d485`), pulled in by `gpui-kit`'s
  default `gpui-pre` feature. No git dependencies were needed.
- Features used: `tree-sitter-sql` (editor, Phase 4); `test-support` as a **dev-dependency** feature. Default features
  already include the `assets` feature.

### Assets / icons

The default `gpui_kit::assets::Assets` bundles only ~106 icons and **omits** several SaveSlot needs
(`database`, `table`, `key-round`, `lock`, `trash`, `server`, `columns-3`, `circle-stop`). The app therefore uses
**`gpui_kit::assets::AllAssets`** (full Lucide catalogue, ~5.6k icons; binary-size cost accepted for now). If binary
size becomes an issue, replace with a custom `AssetSource` embedding only the icons we use. Icons used by the shell:
database, folder, table, eye (view), key-round, play, square, circle-stop, refresh-cw, plus, trash, lock, server,
sun, moon. All exist in `gpui_kit::assets::IconName`.

### Findings from the shell

- `Root` (from `gpui_kit::component::Root`) must wrap the window view; notifications go through
  `WindowExt::push_notification`.
- `gpui_kit::actions!` must be used instead of `gpui::actions!` (the facade does not expose the crate as `gpui`).
- `KeyBinding::new` needs `&'static str`; per-platform bindings use `concat!`-based macros.
- GPUI exposes the OS appearance (`Theme::sync_system_appearance`); the app follows the OS until the user toggles, after
  which the choice is persisted in `state.json`.
- Linux linking needs `libxkbcommon-x11` **dev** symlinks (`-lxkbcommon-x11`); see CONTRIBUTING.md.
- Window bounds are observed via `Context::observe_window_bounds` (not an `App` method).

### Spike outcomes (S6, S7, S8)

See [spikes.md](spikes.md). Short form: S7 passes; S6 API-fitness passes (row **and** column virtualization, custom header hook,
cell selection, `load_more`/`visible_rows_changed`); rectangular multi-cell selection does not exist and must be built in
the delegate (design §9.3 fallback); S8 API checks are outstanding.

### Upgrade policy

At most **one GPUI Kit upgrade per phase**, in its own PR. Stay on the pinned version for the rest of a phase.

## Consequences

- Rust MSRV is dictated by the GPUI snapshot (see ADR-004).
- Only `saveslot-app` may depend on GPUI / GPUI Kit (enforced by `scripts/check-deps.sh` in CI).
