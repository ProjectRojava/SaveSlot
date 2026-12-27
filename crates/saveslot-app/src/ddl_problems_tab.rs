//! The Problems tab of a DDL folder: what the last read left out, where it is and why. It shows
//! the reports the connection holds and follows them; it reads nothing from disk, and asks the
//! main window to open a place.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    div, px, uniform_list,
};
use saveslot_schema::{Report, ReportKind};

use crate::actions::{NextProblem, OpenProblem, PreviousProblem};
use crate::i18n::t;
use crate::keymap::CTX_PROBLEMS;
use crate::notify::Severity;
use crate::profile_connections::{ModelPhase, ProfileConnections};
use crate::ui;

/// Room for the message and, below it, the statement.
const ROW_HEIGHT: f32 = 48.;
const PLACE_WIDTH: f32 = 200.;

pub enum ProblemsEvent {
    /// Show `line` (from 1) of the file at `path`, which is inside the folder by name only.
    Open { path: PathBuf, line: u64 },
}

pub struct DdlProblemsTab {
    conns: Entity<ProfileConnections>,
    /// Every report of the folder, as the connection holds them.
    reports: Arc<[Report]>,
    /// The places in `reports` of the rows shown.
    rows: Vec<usize>,
    show_skipped: bool,
    /// The chosen row, a place in `rows`.
    selected: Option<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<ProblemsEvent> for DdlProblemsTab {}

impl Focusable for DdlProblemsTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Where a report is, as its row says it. A statement has a line; a whole file, a `read_first`
/// entry and the folder as a whole have none worth saying.
fn place(r: &Report) -> String {
    if r.statement.is_empty() {
        r.file.clone()
    } else {
        format!("{}:{}", r.file, r.line)
    }
}

fn kind_label(kind: ReportKind) -> String {
    match kind {
        ReportKind::Unsupported => t!("ddl-problems-not-read"),
        ReportKind::Skipped => t!("ddl-problems-skipped"),
    }
}

impl DdlProblemsTab {
    pub fn new(conns: Entity<ProfileConnections>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&conns, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        let mut this = Self {
            conns,
            reports: Arc::default(),
            rows: Vec::new(),
            show_skipped: false,
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _sub: sub,
        };
        this.follow(cx);
        this
    }

    fn follow(&mut self, cx: &App) {
        let Some(ddl) = &self.conns.read(cx).ddl else {
            return;
        };
        // The connection tells of much more than reads, and the list of a large dump is long.
        if !Arc::ptr_eq(&ddl.reports, &self.reports) {
            let reports = ddl.reports.clone();
            let chosen = self.chosen().cloned();
            self.reports = reports;
            self.list(chosen);
        }
    }

    /// Fills the rows and chooses `chosen` again, also when its file has grown or shrunk above it.
    fn list(&mut self, chosen: Option<Report>) {
        self.rows = (0..self.reports.len())
            .filter(|&i| self.show_skipped || self.reports[i].kind == ReportKind::Unsupported)
            .collect();
        self.selected = chosen.and_then(|old| {
            let same = |r: &Report| {
                (&r.file, &r.message, &r.statement) == (&old.file, &old.message, &old.statement)
            };
            let rows = || self.rows.iter().map(|&i| &self.reports[i]);
            rows().position(|r| *r == old).or_else(|| {
                rows()
                    .enumerate()
                    .filter(|(_, r)| same(r))
                    .min_by_key(|(_, r)| r.line.abs_diff(old.line))
                    .map(|(row, _)| row)
            })
        });
    }

    fn report(&self, row: usize) -> Option<&Report> {
        self.reports.get(*self.rows.get(row)?)
    }

    fn chosen(&self) -> Option<&Report> {
        self.report(self.selected?)
    }

    fn show_skipped(&mut self, show: bool, cx: &mut Context<Self>) {
        let chosen = self.chosen().cloned();
        self.show_skipped = show;
        self.list(chosen);
        cx.notify();
    }

    fn move_by(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let row = match self.selected {
            None => 0,
            Some(row) if down => (row + 1).min(last),
            Some(row) => row.saturating_sub(1),
        };
        self.selected = Some(row);
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Asks for the place of the chosen row, if it has one: a report about a `read_first` entry or
    /// about the folder as a whole is at no line of a file.
    fn open(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.chosen().filter(|r| !r.file.is_empty() && r.line > 0) else {
            return;
        };
        let conns = self.conns.read(cx);
        if let Some(root) = conns.folder_root() {
            cx.emit(ProblemsEvent::Open {
                path: root.join(&r.file),
                line: r.line,
            });
        }
    }

    /// What is said in place of the list when it has no rows.
    pub fn message(&self, cx: &App) -> Option<String> {
        if !self.rows.is_empty() {
            return None;
        }
        let conns = self.conns.read(cx);
        // Nothing has been read yet: that there are no reports says nothing about the files.
        if conns.folder_root().is_none() {
            let phase = conns
                .models
                .get(&conns.primary_database())
                .map(|m| &m.phase);
            return Some(match phase {
                Some(ModelPhase::Failed(why)) => {
                    format!("{}. {why}", t!("ddl-folder-not-read"))
                }
                _ => t!("ddl-folder-reading"),
            });
        }
        Some(match self.reports.len() {
            0 => t!("ddl-problems-none"),
            skipped => t!("ddl-problems-only-skipped", count = skipped),
        })
    }

    #[cfg(test)]
    pub fn rows_for_test(&self) -> Vec<String> {
        (0..self.rows.len())
            .filter_map(|row| self.report(row))
            .map(|r| {
                format!(
                    "{} {} {} [{}]",
                    kind_label(r.kind),
                    place(r),
                    r.message,
                    r.statement
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub fn selected_for_test(&self) -> Option<usize> {
        self.selected
    }

    /// What the list is about, how to use it, and whether the skipped statements are in it.
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let of = |kind| self.reports.iter().filter(|r| r.kind == kind).count();
        let is_read = self.conns.read(cx).folder_root().is_some();
        let (severity, title) = match of(ReportKind::Unsupported) {
            _ if !is_read => (Severity::Info, t!("ddl-problems-title")),
            0 => (Severity::Success, t!("ddl-problems-zero")),
            n => (Severity::Warning, t!("ddl-problems-count", count = n)),
        };
        let (icon, color) = ui::severity_look(severity, cx);
        h_flex()
            .flex_shrink_0()
            .px(ui::space::LG)
            .py(ui::space::MD)
            .gap(ui::space::MD)
            .border_b(ui::border_width(cx))
            .border_color(cx.theme().border)
            .child(Icon::new(icon).size_5().flex_shrink_0().text_color(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        ui::named_label(title)
                            .text_size(ui::text::LG)
                            .font_semibold(),
                    )
                    .children(
                        (!self.rows.is_empty()).then(|| ui::caption(t!("ddl-problems-hint"), cx)),
                    ),
            )
            .child(
                div().debug_selector(|| "show-skipped".into()).child(
                    Switch::new("show-skipped")
                        .small()
                        .label(t!(
                            "ddl-problems-show-skipped",
                            count = of(ReportKind::Skipped)
                        ))
                        .checked(self.show_skipped)
                        .on_click(cx.listener(|this, v: &bool, _, cx| this.show_skipped(*v, cx))),
                ),
            )
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let r = self.report(row)?;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (selected, hover) = (theme.list_active, theme.list_hover);
        let line = crate::theme::edge(theme.border, 0.6, cx);
        // The word and the icon tell the two apart; the colour only helps.
        let (icon, color) = match r.kind {
            ReportKind::Unsupported => ui::severity_look(Severity::Warning, cx),
            ReportKind::Skipped => ui::severity_look(Severity::Info, cx),
        };
        let place = place(r);
        let full: SharedString = [&place, &r.message, &r.statement]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        // A report about a whole file has no statement: then its one line is in the middle.
        let statement = (!r.statement.is_empty()).then(|| {
            ui::data_font(div().truncate(), cx)
                .font_family(theme.mono_font_family.clone())
                .text_size(ui::text::SM)
                .text_color(muted)
                .child(r.statement.clone())
        });
        Some(
            h_flex()
                .id(("problem", row))
                .debug_selector(move || format!("problem-row-{row}"))
                .w_full()
                .h(px(ROW_HEIGHT))
                .px(ui::space::LG)
                .gap(ui::space::MD)
                .border_b_1()
                .border_color(line)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(self.selected == Some(row), |el| el.bg(selected))
                .child(Icon::new(icon).size_4().flex_shrink_0().text_color(color))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().truncate().child(r.message.clone()))
                        .children(statement),
                )
                .child(ui::badge(kind_label(r.kind), color, cx))
                .child(
                    div()
                        .w(px(PLACE_WIDTH))
                        .flex_shrink_0()
                        .truncate()
                        .text_right()
                        .text_size(ui::text::SM)
                        .child(place),
                )
                .tooltip(move |window, cx| {
                    let full = full.clone();
                    Tooltip::element(move |_, _| div().max_w(px(520.)).child(full.clone()))
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.selected = Some(row);
                    this.open(cx);
                    cx.notify();
                })),
        )
    }
}

impl Render for DdlProblemsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.header(cx);
        let body = match self.message(cx) {
            Some(message) => div()
                .p(ui::space::LG)
                .text_color(cx.theme().muted_foreground)
                .child(message)
                .into_any_element(),
            None => uniform_list(
                "problems",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.filter_map(|row| this.row(row, cx)).collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element(),
        };
        v_flex()
            .key_context(CTX_PROBLEMS)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &PreviousProblem, _, cx| this.move_by(false, cx)))
            .on_action(cx.listener(|this, _: &NextProblem, _, cx| this.move_by(true, cx)))
            .on_action(cx.listener(|this, _: &OpenProblem, _, cx| this.open(cx)))
            .child(header)
            .child(body)
    }
}
