# Recent actions redesign Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a readable Recent actions panel. Steps have plain names, each has a bar showing its share of the action's time, the slowest step is marked, and no time is clipped.

**Architecture:**
- Steps carry an optional display name, set through a `SessionHandle::step(name)` clone.
- A pure helper in `saveslot-core::timing` computes each step's share and the slowest step.
- `op_log.rs` draws the panel with flexible rows.

**Tech Stack:** Rust 2024, GPUI Kit `=0.12.0`, Fluent strings (`en-US.ftl`).

**Spec:** `docs/superpowers/specs/2026-12-17-recent-actions-redesign-design.md`

## Global Constraints

- UI copy in sentence case and plain language. The game feel comes from the layout, not from jargon.
- Game styling applies to this panel only; it uses the theme's font and colours.
- What is timed and grouped is unchanged (ADR-080).
- `saveslot-app` has no tokio and no `EngineKind` branching. Run fmt, clippy (`-D warnings`), check-deps and the full suite. Update the CHANGELOG.

## Review Focus

1. A narrow window must still show every step's time. Rows use a fixed time column and an ellipsis on the name. The look is checked by the owner in a real window.
2. An action with a zero total gets no NaN bar widths. Covered by a core test.
3. A single-step action gets no slowest mark. Covered by a core test.
4. A named clone must not be stored: a stored one would mislabel later work. Covered by review, plus a driver test that the original stays unnamed.
5. Untagged or unnamed steps still read as before (kind · target). Covered by an app unit test.

---

### Task 1: Core: step names and layout

**Files:** `crates/saveslot-core/src/timing.rs`

**Produces:**
- `OpRecord.step: Option<Arc<str>>`.
- `pub struct Split { pub share: f32, pub slowest: bool }`.
- `pub fn splits(e: &LogEntry) -> Vec<Split>`, one per kept step.

- [ ] Tests:
  - `splits_share_the_total_and_mark_the_slowest`: steps of 1, 3 and 6 ms give shares 0.1, 0.3 and 0.6, and only the third is slowest.
  - `a_single_step_is_never_marked_slowest`.
  - `a_zero_total_gives_zero_shares`.
- [ ] Watch them fail, implement, watch them pass.
- [ ] Share is the step's elapsed time over the entry's total. Steps beyond `STEP_KEEP` count in the total but get no bar, so the shares may sum below 1.

### Task 2: Driver: `SessionHandle::step`

**Files:** `crates/saveslot-pg/src/{session.rs,timing.rs}`, `crates/saveslot-pg/tests/timing.rs`

- [ ] Test `a_named_clone_names_its_steps_and_the_original_stays_unnamed`.
- [ ] Add `Timing.step: Option<Arc<str>>`, copy it into each `OpRecord`, and add `pub fn step(&self, name: impl Into<Arc<str>>) -> Self`.

### Task 3: Name the steps

**Files:**
- `data_tab.rs`: Read columns, Read enum labels, Describe table, Estimate rows.
- `profile_connections.rs` (`describe`): Describe for structure view, Read DDL. Also List databases, plus Load objects via `model.rs`.
- `grid/paged.rs`: "Rows a–b" with `saveslot_core::paging::group_digits`, or "Last rows" when the end isn't known yet.
- `query_tab.rs`: Statement n of m.
- `query_tab/result_edit.rs`: Check editable, Re-run.
- `en-US.ftl`: `step-*` keys.

- [ ] Test `opening_a_table_names_its_steps` (PG+CRDB): the open entry's steps include Read columns, Describe table, Estimate rows and a "Rows 1–" step.
- [ ] Extend `TestEntry.steps` to `(OpKind, Option<String>, Option<String>)`, adding the step name.

### Task 4: Redraw the panel

**Files:** `crates/saveslot-app/src/op_log.rs`

- [ ] Unit test `a_step_reads_as_its_name_or_its_kind`. Text comes from `step_label(&OpRecord) -> String`: the name if set, otherwise the kind label.
- [ ] Layout per the spec:
  - width `min(560, window − 32)`;
  - a fixed 64 px right-aligned time column;
  - the action header with a larger total, and a muted meta line (connection · clock · N steps);
  - split rows with a bar track of 160 px, the slowest one in the accent colour with "★ slowest", a failed one red with ✕;
  - "and N more steps".

### Task 5: Docs and verification

- [ ] Update `docs/user/interface.md`, add an ADR-080 note (steps may carry a display name), and add CHANGELOG Changed and Internal lines.
- [ ] Run fmt, clippy, check-deps, and the full suite with PG+CRDB. Run the app suite twice.
