//! A recorded run of a PL/pgSQL routine (Phase 17l, ADR-106): it runs once, on a connection of its
//! own, and is undone. Then the tab steps through what was recorded; the server has no part in
//! that. Values stay in memory and go with the tab.

mod panels;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future as _;
use std::ops::Range;
use std::pin::pin;
use std::rc::Rc;
use std::task::Poll;
use std::time::{Duration, Instant};

use futures_channel::oneshot;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{
    Editor, EditorState, InputHitArea, LineDecoration, LineDecorationProvider, Position,
};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, h_resizable, resizable_panel,
    v_flex, v_resizable,
};
use gpui_kit::{
    Action, AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Render, ScrollHandle, Styled as _, Subscription, Task,
    UniformListScrollHandle, WeakEntity, Window, div, px,
};
use saveslot_core::recording::{
    Breakpoints, Limit, Limits, Recording, RunEnd, VALUE_CHARS, Value, fields,
};
use saveslot_core::{CoreError, StatementOutcome};
use saveslot_pg::record::{RecordError, RecordRequest, RecordRun, record};
use saveslot_store::HistoryEntry;

use crate::actions::*;
use crate::grid::{ResultSetDelegate, error_text};
use crate::i18n::t;
use crate::keymap::CTX_RECORDING;
use crate::notify::Severity;
use crate::profile_connections::{ProfileConnections, unix_now};
use crate::record_dialog::{Filled, RecordStart};
use crate::routine_tab::RoutineTab;
use crate::state::AppState;
use crate::ui;

/// How often the count of steps is read while it runs.
const TICK: Duration = Duration::from_millis(200);

pub enum RecordingEvent {
    /// Another run, with what was filled in for this one.
    Again,
}

impl EventEmitter<RecordingEvent> for RecordingTab {}

enum Phase {
    Running {
        steps: usize,
        cancelling: bool,
    },
    /// Nothing ran, and why.
    Refused(String),
    Done,
}

/// The fields of a record as people read them.
fn shown_fields(record: &Value) -> Vec<(String, Option<String>)> {
    let text = record.text.as_deref().filter(|_| !record.cut);
    let raw = text.and_then(fields).unwrap_or_default();
    let shown = |json: String| {
        let value = Value {
            text: (json != "null").then_some(json),
            cut: false,
        };
        value.shown()
    };
    raw.into_iter().map(|(n, v)| (n, shown(v))).collect()
}

/// The lines the source marks, from 0.
#[derive(Default)]
struct Marks {
    current: Option<usize>,
    failed: Option<usize>,
    breakpoints: Vec<usize>,
}

/// The icons beside the lines. The editor draws the file at a path as it is: the icon resolver has
/// no say, so a drawing that only SaveSlot has needs its own path.
const BREAKPOINT: &str = "icons/pixel/breakpoint.svg";
const FAILED: &str = "icons/circle-x.svg";
const CURRENT: &str = "icons/chevron-right.svg";

struct SourceMarks(Rc<RefCell<Marks>>);

impl LineDecorationProvider for SourceMarks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let marks = self.0.borrow();
        let theme = cx.theme();
        rows.filter_map(|row| {
            let mut line = LineDecoration::new(row);
            let here = marks.current == Some(row);
            let failed = marks.failed == Some(row);
            let stops = marks.breakpoints.contains(&row);
            if failed {
                line = line.with_background(theme.danger.opacity(0.18));
            } else if here {
                line = line.with_background(theme.accent.opacity(0.25));
            }
            if stops {
                line = line.with_gutter_icon(BREAKPOINT, theme.danger);
            } else if failed {
                line = line.with_gutter_icon(FAILED, theme.danger);
            } else if here {
                line = line.with_gutter_icon(CURRENT, theme.foreground);
            }
            (here || failed || stops).then_some(line)
        })
        .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

struct Source {
    editor: Entity<EditorState>,
    marks: Rc<RefCell<Marks>>,
}

/// A variable of the frame that is shown.
struct Variable {
    name: String,
    /// `None` is NULL.
    text: Option<String>,
    cut: bool,
    changed: bool,
    /// The fields of a record.
    fields: Vec<(String, Option<String>)>,
}

/// A list that Tab reaches and the arrow keys scroll: its rows may have nothing to focus, and Tab
/// only goes to rows that are in sight.
struct ScrollArea {
    focus: FocusHandle,
    list: UniformListScrollHandle,
}

impl ScrollArea {
    fn new(cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            list: UniformListScrollHandle::new(),
        }
    }

    fn handle(&self) -> ScrollHandle {
        self.list.0.borrow().base_handle.clone()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Below {
    Messages,
    Result,
}

/// What the tab was opened with, for another run.
pub struct Origin {
    pub start: RecordStart,
    pub filled: Filled,
    pub editor: WeakEntity<RoutineTab>,
}

pub struct RecordingTab {
    conns: Entity<ProfileConnections>,
    pub origin: Origin,
    phase: Phase,
    cancel: Option<oneshot::Sender<()>>,
    recording: Option<Rc<Recording>>,
    at: usize,
    /// The frame that is shown: 0 is the call of the current step, 1 its caller.
    frame: usize,
    breakpoints: Breakpoints,
    /// By routine; made when first shown.
    sources: BTreeMap<usize, Source>,
    /// The routine that is shown, and its line.
    shown: (usize, Option<u32>),
    variables: Vec<Variable>,
    /// The frame has not run a step yet: it sets up its variables.
    starting: bool,
    /// The line the variables are from, when it is not the line of the frame.
    as_of: Option<u32>,
    /// Records that are open, by routine and name.
    open: BTreeSet<(usize, String)>,
    below: Below,
    result: Option<Entity<TableState<ResultSetDelegate>>>,
    focus: FocusHandle,
    variables_area: ScrollArea,
    calls_area: ScrollArea,
    messages_area: ScrollArea,
    _keys: Option<Subscription>,
    /// Dropping it ends the run.
    _run: Task<()>,
}

impl RecordingTab {
    pub fn new(
        origin: Origin,
        request: RecordRequest,
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (profile, password) = conns.read(cx).connection_params(&origin.start.database);
        let runtime = cx.global::<AppState>().runtime.clone();
        let run = record(&runtime, &profile, password, request);
        let (cancel, cancelled) = oneshot::channel();
        let run = Self::follow(run, cancelled, window, cx);
        Self {
            cancel: Some(cancel),
            _run: run,
            ..Self::empty(origin, conns, cx)
        }
    }

    fn empty(origin: Origin, conns: Entity<ProfileConnections>, cx: &mut Context<Self>) -> Self {
        Self {
            conns,
            origin,
            phase: Phase::Running {
                steps: 0,
                cancelling: false,
            },
            cancel: None,
            recording: None,
            at: 0,
            frame: 0,
            breakpoints: Breakpoints::default(),
            sources: BTreeMap::new(),
            shown: (0, None),
            variables: Vec::new(),
            starting: false,
            as_of: None,
            open: BTreeSet::new(),
            below: Below::Messages,
            result: None,
            focus: cx.focus_handle(),
            variables_area: ScrollArea::new(cx),
            calls_area: ScrollArea::new(cx),
            messages_area: ScrollArea::new(cx),
            _keys: None,
            _run: Task::ready(()),
        }
    }

    /// Wait for the end of the run, and count its steps until then.
    fn follow(
        mut run: RecordRun,
        cancelled: oneshot::Receiver<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let started = Instant::now();
        cx.spawn_in(window, async move |this, cx| {
            let mut cancelled = Some(cancelled);
            let result = loop {
                enum Next {
                    Ended(Box<Result<Recording, RecordError>>),
                    Cancel,
                    Count,
                }
                let next = {
                    let mut ended = pin!(run.finished());
                    let mut tick = pin!(cx.background_executor().timer(TICK));
                    std::future::poll_fn(|cx| {
                        if let Poll::Ready(r) = ended.as_mut().poll(cx) {
                            return Poll::Ready(Next::Ended(Box::new(r)));
                        }
                        if let Some(c) = cancelled.as_mut()
                            && pin!(c).poll(cx).is_ready()
                        {
                            return Poll::Ready(Next::Cancel);
                        }
                        tick.as_mut().poll(cx).map(|_| Next::Count)
                    })
                    .await
                };
                match next {
                    Next::Ended(result) => break *result,
                    Next::Cancel => {
                        cancelled = None;
                        run.cancel();
                    }
                    Next::Count => {
                        let now = run.steps();
                        let counted = this.update(cx, |this, cx| {
                            if let Phase::Running { steps, .. } = &mut this.phase {
                                *steps = now;
                                cx.notify();
                            }
                        });
                        if counted.is_err() {
                            return;
                        }
                    }
                }
            };
            this.update_in(cx, |this, window, cx| {
                this.ended(result, started.elapsed(), window, cx);
            })
            .ok();
        })
    }

    fn ended(
        &mut self,
        result: Result<Recording, RecordError>,
        took: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel = None;
        match result {
            Err(why) => self.phase = Phase::Refused(refusal(&why)),
            Ok(recording) => {
                self.keep_in_history(&recording, took, cx);
                if let RunEnd::Finished(StatementOutcome::Rows(rows)) = &recording.end {
                    let engine = self.conns.read(cx).session.info().engine;
                    let dialect = saveslot_core::dialect_for(engine);
                    let rows = ResultSetDelegate::new(rows.clone(), dialect).copy_only();
                    let table =
                        cx.new(|cx| TableState::new(rows, window, cx).cell_selectable(true));
                    // A click selects by itself; a key only moves the table's cell.
                    self._keys = Some(cx.subscribe(&table, |_, table, ev: &TableEvent, cx| {
                        if let TableEvent::SelectCell(row, col) = ev {
                            table.update(cx, |t, cx| {
                                let d = t.delegate_mut();
                                if d.selection().focus() != Some((*row, *col)) {
                                    d.select_cell(*row, *col, false);
                                    cx.notify();
                                }
                            });
                        }
                    }));
                    self.result = Some(table);
                }
                if recording.messages.is_empty() && matches!(recording.end, RunEnd::Finished(_)) {
                    self.below = Below::Result;
                }
                self.phase = Phase::Done;
                self.recording = Some(Rc::new(recording));
                self.show(window, cx);
            }
        }
        cx.notify();
    }

    /// The statement as it was written: its values are not in it.
    fn keep_in_history(&self, r: &Recording, took: Duration, cx: &mut Context<Self>) {
        let (outcome, rows) = match &r.end {
            _ if r.limit.is_some() => ("cancelled", None),
            RunEnd::Finished(StatementOutcome::Rows(rows)) => ("ok", Some(rows.rows.len() as u64)),
            RunEnd::Finished(StatementOutcome::Command { rows_affected, .. }) => {
                ("ok", Some(*rows_affected))
            }
            RunEnd::Cancelled => ("cancelled", None),
            RunEnd::Finished(StatementOutcome::Error(_))
            | RunEnd::Failed(_)
            | RunEnd::ConnectionLost(_) => ("error", None),
        };
        let entry = HistoryEntry {
            ts: unix_now(),
            profile_id: self.conns.read(cx).profile.id.to_string(),
            database: self.origin.start.database.clone(),
            sql: format!("-- recorded, then undone\n{}", self.origin.filled.statement),
            duration_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            outcome: outcome.into(),
            rows,
            truncated: false,
        };
        if let Err(e) = cx.global::<AppState>().history.append(entry) {
            tracing::warn!(error = %e, "could not write query history");
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.send(()).ok();
        }
        if let Phase::Running { cancelling, .. } = &mut self.phase {
            *cancelling = true;
        }
        cx.notify();
    }

    /// The selected cells of the result.
    fn copy_cells(&self, cx: &mut Context<Self>) {
        let text = self.result.as_ref().and_then(|table| {
            let d = table.read(cx).delegate();
            let one = || d.selection().focus().and_then(|(r, c)| d.raw(r, c));
            d.range_text()
                .or_else(|| one().map(Option::unwrap_or_default))
        });
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    // ---- moving --------------------------------------------------------------------------------

    fn go(&mut self, to: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = to {
            self.at = to;
            self.frame = 0;
            self.show(window, cx);
        }
    }

    fn step(
        &mut self,
        to: impl FnOnce(&Recording, usize, &Breakpoints) -> Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = self
            .recording
            .as_ref()
            .and_then(|r| to(r, self.at, &self.breakpoints));
        self.go(to, window, cx);
    }

    fn show_frame(&mut self, frame: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.frame = frame;
        self.show(window, cx);
    }

    /// Bring the source, the line and the variables of the chosen frame on screen.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.recording.clone() else {
            return;
        };
        self.variables.clear();
        self.as_of = None;
        self.shown = (0, None);
        self.starting = false;
        let frame = r.moments.get(self.at).and_then(|m| m.stack.get(self.frame));
        if let Some(frame) = frame {
            let routine = r.calls.get(frame.call).map_or(0, |c| c.routine);
            let moment = frame.moment.and_then(|i| Some((i, r.moments.get(i)?)));
            self.starting = moment.is_none();
            let step = moment.and_then(|(_, m)| r.routines.get(routine)?.steps.get(m.step));
            let line = frame.line.or(step.map(|s| s.line));
            self.shown = (routine, line);
            self.as_of = step.map(|s| s.line).filter(|l| Some(*l) != line);
            if let (Some((i, m)), Some(step)) = (moment, step) {
                let changed = if self.frame == 0 {
                    r.changed(i)
                } else {
                    Vec::new()
                };
                self.variables = step
                    .variables
                    .iter()
                    .zip(&m.values)
                    .enumerate()
                    .map(|(i, (name, value))| Variable {
                        name: name.clone(),
                        text: value.shown(),
                        cut: value.cut,
                        changed: changed.get(i).copied().unwrap_or(false),
                        fields: shown_fields(value),
                    })
                    .collect();
            }
        }
        self.mark(&r, window, cx);
        cx.notify();
    }

    /// Mark the lines of the source that is shown, and scroll to the current one.
    fn mark(&mut self, r: &Recording, window: &mut Window, cx: &mut Context<Self>) {
        let (routine, line) = self.shown;
        let row = |line: u32| (line as usize).saturating_sub(1);
        let source = self.sources.entry(routine).or_insert_with(|| {
            let text = r.routines.get(routine).map_or("", |r| &r.text).to_owned();
            let marks = Rc::new(RefCell::new(Marks::default()));
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
                    .folding(false)
                    .default_value(text)
            });
            editor.update(cx, |e, cx| {
                let marks = Rc::new(SourceMarks(marks.clone()));
                e.create_line_decorations_collection(marks, cx);
            });
            Source { editor, marks }
        });
        let failed = r.error_at.filter(|(of, _)| *of == routine);
        *source.marks.borrow_mut() = Marks {
            current: line.map(row),
            failed: failed.map(|(_, line)| row(line)),
            breakpoints: self
                .breakpoints
                .lines(r, routine)
                .into_iter()
                .map(row)
                .collect(),
        };
        if let Some(line) = line {
            // Moving the cursor scrolls, and takes the focus: it stays where it was.
            let focused = window.focused(cx);
            source.editor.update(cx, |e, cx| {
                e.set_cursor_position(Position::new(line.saturating_sub(1), 0), window, cx);
            });
            if let Some(focused) = focused {
                window.focus(&focused, cx);
            }
        }
    }

    /// The breakpoint of a line of the source that is shown, from 1.
    fn toggle_breakpoint(&mut self, line: usize, cx: &mut Context<Self>) {
        let (Some(r), Ok(line)) = (self.recording.clone(), u32::try_from(line)) else {
            return;
        };
        let routine = self.shown.0;
        self.breakpoints.toggle(&r, routine, line);
        if let Some(source) = self.sources.get(&routine) {
            let lines = self.breakpoints.lines(&r, routine);
            source.marks.borrow_mut().breakpoints = lines
                .into_iter()
                .map(|l| (l as usize).saturating_sub(1))
                .collect();
        }
        cx.notify();
    }

    fn toggle_at_cursor(&mut self, cx: &mut Context<Self>) {
        let source = self.sources.get(&self.shown.0);
        if let Some(row) = source.map(|s| s.editor.read(cx).cursor_position().line as usize) {
            self.toggle_breakpoint(row + 1, cx);
        }
    }

    fn click_source(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let hit = self
            .sources
            .get(&self.shown.0)
            .filter(|_| ev.button == MouseButton::Left)
            .and_then(|s| s.editor.read(cx).hit_test(ev.position));
        if let Some(hit) = hit
            && matches!(hit.area, InputHitArea::Gutter { .. })
            && let Some(row) = hit.row
        {
            cx.stop_propagation();
            self.toggle_breakpoint(row + 1, cx);
        }
    }

    // ---- drawing -------------------------------------------------------------------------------

    fn routine_name(r: &Recording, routine: usize) -> String {
        r.routines
            .get(routine)
            .map(|r| format!("{}.{}", r.schema, r.name))
            .unwrap_or_default()
    }

    /// Where the replay stands, in words.
    fn position(&self, r: &Recording) -> String {
        let (routine, line) = self.shown;
        let (step, count) = (self.at + 1, r.moments.len());
        let name = Self::routine_name(r, routine);
        match line {
            _ if r.moments.is_empty() => String::new(),
            None => t!(
                "recording-at-start",
                step = step,
                count = count,
                name = name
            ),
            Some(line) if self.frame == 0 => t!(
                "recording-position",
                step = step,
                count = count,
                line = line,
                name = name
            ),
            Some(line) => t!(
                "recording-at-caller",
                step = step,
                count = count,
                line = line,
                name = name
            ),
        }
    }

    fn toolbar(&self, r: &Recording, cx: &mut Context<Self>) -> Div {
        let back = r.step_back(self.at).is_some();
        let on = r.step_into(self.at).is_some();
        let button = |id: &'static str, icon, label: String, action: &dyn Action, on: bool| {
            let run = action.boxed_clone();
            Button::new(id)
                .small()
                .icon(icon)
                .label(label.clone())
                .tooltip_with_action(label, action, Some(CTX_RECORDING))
                .disabled(!on)
                .on_click(move |_, window, cx| window.dispatch_action(run.boxed_clone(), cx))
        };
        ui::toolbar(cx)
            // In a narrow window it takes two rows.
            .h_auto()
            .min_h(ui::TOOLBAR_HEIGHT)
            .py(ui::space::XS)
            .flex_wrap()
            .child(button(
                "recording-back",
                IconName::ArrowLeft,
                t!("recording-back"),
                &StepBack,
                back,
            ))
            .child(button(
                "recording-over",
                IconName::ArrowRight,
                t!("recording-over"),
                &StepOver,
                on,
            ))
            .child(button(
                "recording-into",
                IconName::ArrowDown,
                t!("recording-into"),
                &StepInto,
                on,
            ))
            .child(button(
                "recording-out",
                IconName::ArrowUp,
                t!("recording-out"),
                &StepOut,
                on,
            ))
            .child(ui::separator(cx))
            .child(button(
                "recording-previous",
                IconName::ChevronLeft,
                t!("recording-previous"),
                &PreviousBreakpoint,
                back && !self.breakpoints.is_empty(),
            ))
            .child(button(
                "recording-next",
                IconName::ChevronRight,
                t!("recording-next"),
                &NextBreakpoint,
                on && !self.breakpoints.is_empty(),
            ))
            .child(ui::separator(cx))
            .child(self.again_button(cx))
            .child(ui::spacer())
            .child(ui::named_label(self.position(r)).font_semibold())
    }

    /// How far the replay is, as a line below the toolbar.
    fn progress(&self, r: &Recording, cx: &App) -> Div {
        let part = (self.at + 1) as f32 / r.moments.len().max(1) as f32;
        div()
            .flex_shrink_0()
            .w_full()
            .h(px(3.))
            .bg(cx.theme().muted)
            .child(
                div()
                    .h_full()
                    .w(gpui_kit::relative(part))
                    .bg(cx.theme().primary),
            )
    }

    fn again_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("recording-again")
            .small()
            .icon(IconName::RefreshCw)
            .label(t!("recording-again"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(RecordingEvent::Again)))
    }

    /// How the run ended, where that needs saying.
    fn end_note(r: &Recording) -> Vec<(bool, String)> {
        let mut notes = Vec::new();
        match (&r.limit, &r.end) {
            (Some(Limit::Steps), _) => notes.push((
                false,
                t!(
                    "recording-too-many-steps",
                    count = grouped(Limits::default().steps)
                ),
            )),
            (Some(Limit::Bytes), _) => {
                let mb = Limits::default().bytes / (1024 * 1024);
                notes.push((false, t!("recording-too-large", mb = mb)));
            }
            (None, RunEnd::Cancelled) => notes.push((false, t!("recording-cancelled"))),
            (None, RunEnd::ConnectionLost(why)) => {
                notes.push((true, t!("recording-connection-lost", why = why.clone())));
            }
            (None, RunEnd::Failed(e) | RunEnd::Finished(StatementOutcome::Error(e))) => {
                let why = error_text(&CoreError::Db(Box::new(e.clone())));
                notes.push((
                    true,
                    match r.error_at {
                        Some((routine, line)) => t!(
                            "recording-failed-at",
                            line = line,
                            name = Self::routine_name(r, routine),
                            why = why
                        ),
                        None => t!("recording-failed", why = why),
                    },
                ));
                if e.sqlstate == "2D000" {
                    notes.push((true, t!("recording-ends-transaction")));
                }
            }
            (None, RunEnd::Finished(_)) => {}
        }
        if r.moments.is_empty() {
            notes.push((false, t!("recording-not-entered")));
        }
        notes
    }

    fn source(&self, r: &Recording, cx: &mut Context<Self>) -> Div {
        let name = Self::routine_name(r, self.shown.0);
        let editor = self.sources.get(&self.shown.0).map(|s| {
            Editor::new(&s.editor)
                .readonly(true)
                .aria_label(t!("recording-source", name = name.clone()))
                .h(gpui_kit::relative(1.))
        });
        v_flex()
            .size_full()
            .child(Self::band(IconName::SquareFunction, name, None, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.click_source(ev, cx);
                    }))
                    .children(editor),
            )
    }

    fn replay(&self, r: &Recording, cx: &mut Context<Self>) -> AnyElement {
        let notes: Vec<Div> = Self::end_note(r)
            .into_iter()
            .map(|(bad, text)| {
                let severity = if bad {
                    Severity::Error
                } else {
                    Severity::Warning
                };
                div()
                    .flex_shrink_0()
                    .p(ui::space::SM)
                    .child(ui::message(severity, text, None, cx))
            })
            .collect();
        v_flex()
            .size_full()
            .child(self.toolbar(r, cx))
            .child(self.progress(r, cx))
            .children(notes)
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable("recording-rows")
                        .child(
                            resizable_panel().child(
                                h_resizable("recording-columns")
                                    .child(resizable_panel().child(self.source(r, cx)))
                                    .child(
                                        resizable_panel().size(px(360.)).child(self.side(r, cx)),
                                    ),
                            ),
                        )
                        .child(resizable_panel().size(px(180.)).child(self.below(r, cx))),
                ),
            )
            .into_any_element()
    }

    fn running(&self, steps: usize, cancelling: bool, cx: &mut Context<Self>) -> AnyElement {
        let label = match cancelling {
            true => t!("recording-cancelling"),
            false => t!("recording-running", count = steps),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(ui::space::MD)
            .child(ui::loading_inline(label, cx))
            .child(
                Button::new("recording-cancel")
                    .small()
                    .label(t!("recording-cancel"))
                    .disabled(cancelling)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .into_any_element()
    }
}

/// 10000 as 10,000.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// Why nothing ran.
fn refusal(e: &RecordError) -> String {
    match e {
        RecordError::Connect(e) => t!("recording-not-connected", why = error_text(e)),
        RecordError::ReadOnly => t!("record-read-only"),
        RecordError::OldStrings => t!("recording-old-strings"),
        RecordError::Statement(why) => crate::record_dialog::why_not_run(*why),
        RecordError::Refused { routine, error } => t!(
            "recording-refused",
            name = routine.clone(),
            why = error_text(&CoreError::Db(error.clone()))
        ),
    }
}

impl Focusable for RecordingTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RecordingTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.phase, self.recording.clone()) {
            (Phase::Running { steps, cancelling }, _) => self.running(*steps, *cancelling, cx),
            (Phase::Done, Some(r)) => self.replay(&r, cx),
            (Phase::Refused(why), _) => ui::error_state(
                t!("recording-nothing-ran"),
                why.clone(),
                vec![self.again_button(cx).into_any_element()],
                cx,
            )
            .into_any_element(),
            (Phase::Done, None) => div().into_any_element(),
        };
        div()
            .key_context(CTX_RECORDING)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &StepBack, window, cx| {
                this.step(|r, at, _| r.step_back(at), window, cx);
            }))
            .on_action(cx.listener(|this, _: &StepInto, window, cx| {
                this.step(|r, at, _| r.step_into(at), window, cx);
            }))
            .on_action(cx.listener(|this, _: &StepOver, window, cx| {
                this.step(Recording::step_over, window, cx);
            }))
            .on_action(cx.listener(|this, _: &StepOut, window, cx| {
                this.step(Recording::step_out, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextBreakpoint, window, cx| {
                this.step(Recording::next_breakpoint, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousBreakpoint, window, cx| {
                this.step(Recording::previous_breakpoint, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleBreakpoint, _, cx| this.toggle_at_cursor(cx)))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_cells(cx)))
            .on_action(cx.listener(|this, _: &RecordAgain, _, cx| {
                if !matches!(this.phase, Phase::Running { .. }) {
                    cx.emit(RecordingEvent::Again);
                }
            }))
            .child(body)
    }
}

#[cfg(test)]
pub const GUTTER_ICONS: [&str; 3] = [BREAKPOINT, FAILED, CURRENT];

#[cfg(test)]
impl RecordingTab {
    /// Of the variables, the calls and the messages: whether it has the focus, how far it is
    /// scrolled, and how far it can be.
    pub fn areas_for_test(&self, window: &Window) -> [(bool, f32, f32); 3] {
        [&self.variables_area, &self.calls_area, &self.messages_area].map(|a| {
            let handle = a.handle();
            (
                a.focus.is_focused(window),
                -f32::from(handle.offset().y),
                f32::from(handle.max_offset().y),
            )
        })
    }

    /// As if `recording` had just been made.
    pub fn of_for_test(
        origin: Origin,
        recording: Recording,
        conns: Entity<ProfileConnections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(origin, conns, cx);
        this.ended(Ok(recording), Duration::ZERO, window, cx);
        this
    }

    pub fn is_running_for_test(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub fn recording_for_test(&self) -> Option<Rc<Recording>> {
        self.recording.clone()
    }

    pub fn refusal_for_test(&self) -> Option<&str> {
        match &self.phase {
            Phase::Refused(why) => Some(why),
            _ => None,
        }
    }

    pub fn steps_for_test(&self) -> usize {
        match self.phase {
            Phase::Running { steps, .. } => steps,
            _ => 0,
        }
    }

    pub fn result_for_test(&self) -> Option<Entity<TableState<ResultSetDelegate>>> {
        self.result.clone()
    }

    pub fn at_for_test(&self) -> usize {
        self.at
    }

    /// The routine and line that are shown.
    pub fn place_for_test(&self) -> (String, Option<u32>) {
        let name = self
            .recording
            .as_ref()
            .and_then(|r| r.routines.get(self.shown.0));
        (
            name.map(|r| r.name.clone()).unwrap_or_default(),
            self.shown.1,
        )
    }

    /// Name, value and whether it changed.
    pub fn variables_for_test(&self) -> Vec<(String, Option<String>, bool)> {
        let of = |v: &Variable| (v.name.clone(), v.text.clone(), v.changed);
        self.variables.iter().map(of).collect()
    }

    /// The lines with a breakpoint, from 1, as they are marked.
    pub fn breakpoints_for_test(&self) -> Vec<usize> {
        let source = self.sources.get(&self.shown.0);
        source.map_or(Vec::new(), |s| {
            s.marks.borrow().breakpoints.iter().map(|r| r + 1).collect()
        })
    }

    /// The line marked as the one that failed, from 1.
    pub fn failed_line_for_test(&self) -> Option<usize> {
        let source = self.sources.get(&self.shown.0)?;
        source.marks.borrow().failed.map(|r| r + 1)
    }

    pub fn editor_for_test(&self) -> Option<Entity<EditorState>> {
        Some(self.sources.get(&self.shown.0)?.editor.clone())
    }
}
