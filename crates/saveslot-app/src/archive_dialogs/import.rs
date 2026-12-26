//! The import: what a file would add and change, what of it needs a look first, and after it what
//! was done. Nothing changes before **Import**.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, px,
};
use saveslot_core::archive::{Archive, CarefulPart, Section};
use saveslot_core::text_diff::diff_text;
use saveslot_store::{
    Careful, CarefulId, Change, ImportError, Item, Preview, Report, SectionPreview, Setup, Ticks,
    compare, merged,
};

use super::{
    WIDTH, judge, left_out_lines, line, read_setup, scroll_height, section_name, setup_changed,
};
use crate::connection_manager::ConnectionManager;
use crate::diff_view::DiffView;
use crate::history_view::editor_form;
use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::settings_view::label_of;
use crate::state::AppState;
use crate::ui;

/// A part with so few items shows them at once.
const FEW: usize = 3;
/// A command or script scrolls after ten lines.
const SCRIPT_HEIGHT: f32 = 180.;

pub(crate) struct ImportDialog {
    manager: Entity<ConnectionManager>,
    file: String,
    state: State,
    /// Reads or compares.
    working: Option<Task<()>>,
    /// The start of the page: what comes in must be passed on the way to its buttons.
    start: FocusHandle,
}

enum State {
    Reading,
    /// Why the file cannot be used.
    Refused(String),
    Shown(Box<Shown>),
    Done {
        report: Report,
        /// The folder with the files as they were.
        copies: Option<PathBuf>,
    },
}

struct Shown {
    archive: Arc<Archive>,
    /// What in the file was not understood.
    notes: Vec<String>,
    /// What the preview was made from.
    setup: Setup,
    preview: Preview,
    ticks: Ticks,
    /// The parts whose items are shown.
    open: BTreeSet<Section>,
    /// What happened to the last try.
    said: Option<String>,
}

impl Shown {
    fn new(archive: Arc<Archive>, notes: Vec<String>, setup: Setup, preview: Preview) -> Self {
        let few = preview.sections.iter();
        let few = few.filter(|s| s.items.len() + s.left_out.len() <= FEW);
        Self {
            ticks: Ticks {
                sections: with_items(&preview).collect(),
                ..Ticks::default()
            },
            open: few.map(|s| s.section).collect(),
            archive,
            notes,
            setup,
            preview,
            said: None,
        }
    }

    /// Something here changed. What the user has decided stays, but a tick only for what is still
    /// the same text.
    fn compared_again(&mut self, setup: Setup, preview: Preview) {
        let refused: BTreeSet<Section> = with_items(&self.preview)
            .filter(|s| !self.ticks.sections.contains(s))
            .collect();
        self.ticks.sections = with_items(&preview)
            .filter(|s| !refused.contains(s))
            .collect();
        let before = std::mem::replace(&mut self.preview, preview);
        let same = self.preview.careful.iter();
        let same =
            same.filter(|c| before.careful.contains(c) && self.ticks.careful.contains(&c.id));
        self.ticks.careful = same.map(|c| c.id.clone()).collect();
        self.setup = setup;
        self.said = Some(t!("archive-changed-meanwhile"));
    }

    /// A part of a connection has no place to go without it.
    fn can_tick(&self, id: &CarefulId) -> bool {
        !matches!(id, CarefulId::Connection(..))
            || self.ticks.sections.contains(&Section::DataSources)
    }

    fn is_ticked(&self, id: &CarefulId) -> bool {
        self.ticks.careful.contains(id) && self.can_tick(id)
    }

    fn ticks(&self) -> Ticks {
        let careful = self.ticks.careful.iter();
        Ticks {
            sections: self.ticks.sections.clone(),
            careful: careful.filter(|id| self.can_tick(id)).cloned().collect(),
        }
    }

    fn all_careful_ticked(&self) -> bool {
        let mut can = self.preview.careful.iter().filter(|c| self.can_tick(&c.id));
        can.all(|c| self.ticks.careful.contains(&c.id))
    }
}

fn with_items(preview: &Preview) -> impl Iterator<Item = Section> {
    let sections = preview.sections.iter();
    sections.filter(|s| !s.items.is_empty()).map(|s| s.section)
}

impl ImportDialog {
    fn new(
        manager: Entity<ConnectionManager>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = cx.global::<AppState>().store.clone();
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let file = file.into_owned();
        let reading = cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let (archive, notes) = store.read_archive(&path).map_err(|e| e.to_string())?;
                    let setup = read_setup(&store);
                    let preview = compare(&archive, &setup, &judge);
                    Ok::<_, String>(Shown::new(Arc::new(archive), notes, setup, preview))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                window.focus(&this.start, cx);
                this.state = match read {
                    Ok(shown) => State::Shown(Box::new(shown)),
                    Err(why) => State::Refused(why),
                };
                cx.notify();
            })
            .ok();
        });
        Self {
            manager,
            file,
            state: State::Reading,
            working: Some(reading),
            start: cx.focus_handle(),
        }
    }

    fn shown_mut(&mut self) -> Option<&mut Shown> {
        match &mut self.state {
            State::Shown(shown) => Some(shown),
            _ => None,
        }
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let State::Shown(shown) = &mut self.state else {
            return;
        };
        let store = cx.global::<AppState>().store.clone();
        let new = match merged(&shown.archive, &shown.setup, &judge, &shown.ticks()) {
            Ok(new) => new,
            Err(e) => {
                shown.said = Some(t!("archive-not-imported", why = e.to_string()));
                return cx.notify();
            }
        };
        // Here and not in the background: until the new files are read, a change of the theme or
        // of a connection would write the old ones back.
        match store.import(&new, &shown.setup) {
            Ok(copies) => {
                let report = new.report;
                self.state = State::Done { report, copies };
                setup_changed(&self.manager, window, cx);
            }
            Err(ImportError::Changed(now)) => self.compare_again(*now, window, cx),
            Err(ImportError::Write {
                path,
                source,
                put_back,
            }) => {
                let why = format!("{}: {source}", path.display());
                shown.said = Some(match put_back {
                    true => t!("archive-not-imported", why = why),
                    false => t!("archive-half-imported", why = why),
                });
                if !put_back {
                    setup_changed(&self.manager, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn compare_again(&mut self, now: Setup, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut() else {
            return;
        };
        let archive = shown.archive.clone();
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let (now, preview) = cx
                .background_spawn(async move {
                    let preview = compare(&archive, &now, &judge);
                    (now, preview)
                })
                .await;
            this.update(cx, |this, cx| {
                this.working = None;
                if let Some(shown) = this.shown_mut() {
                    shown.compared_again(now, preview);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn tick_section(&mut self, section: Section, on: bool, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown_mut() {
            match on {
                true => shown.ticks.sections.insert(section),
                false => shown.ticks.sections.remove(&section),
            };
        }
        cx.notify();
    }

    fn tick_careful(&mut self, id: &CarefulId, on: bool, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown_mut() {
            match on {
                true => shown.ticks.careful.insert(id.clone()),
                false => shown.ticks.careful.remove(id),
            };
        }
        cx.notify();
    }

    fn tick_all_careful(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown_mut() {
            let all = shown.preview.careful.iter();
            let all = all.filter(|c| on && shown.can_tick(&c.id));
            shown.ticks.careful = all.map(|c| c.id.clone()).collect();
        }
        cx.notify();
    }

    fn compare_texts(
        &mut self,
        title: String,
        from: String,
        to: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let diff = cx
                .background_spawn(async move { diff_text(&editor_form(&from), &editor_form(&to)) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                let (here, there) = (t!("archive-here"), t!("archive-in-file"));
                let view = cx.new(|cx| DiffView::text(here.into(), there.into(), diff, cx));
                window.open_dialog(cx, move |dialog, window, _| {
                    let height =
                        (window.viewport_size().height - px(140.)).clamp(px(120.), px(520.));
                    dialog.title(title.clone()).width(px(920.)).child(
                        div()
                            .debug_selector(|| "archive-diff".into())
                            .h(height)
                            .child(view.clone()),
                    )
                });
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- drawing -------------------------------------------------------------------------------

    fn section(&self, shown: &Shown, part: &SectionPreview, cx: &mut Context<Self>) -> Option<Div> {
        let section = part.section;
        let name = section_name(section);
        let has_careful = |tools: bool| {
            let mut all = shown.preview.careful.iter();
            all.any(|c| matches!(c.id, CarefulId::Tool(_)) == tools)
        };
        // Each tool is looked at first, so there is nothing to say of them here.
        if section == Section::Tools && part.left_out.is_empty() && has_careful(true) {
            return None;
        }
        let new = part.items.iter();
        let new = new.filter(|i| matches!(i.change, Change::New(_))).count();
        let changed = part.items.len() - new;
        let mut said: Vec<String> = Vec::new();
        if part.items.is_empty() && part.left_out.is_empty() && part.same > 0 {
            said.push(t!("archive-have-all", n = part.same));
        } else {
            let counts = [
                (new, "archive-new"),
                (changed, "archive-changes"),
                (part.same, "archive-same"),
                (part.left_out.len(), "archive-left-out"),
            ];
            let counts = counts.into_iter().filter(|(n, _)| *n > 0);
            said.extend(counts.map(|(n, key)| t!(key, n = n)));
        }
        let said = said.join(" · ");
        let ix = section as usize;
        let is_open = shown.open.contains(&section);
        let has_more = !part.items.is_empty() || !part.left_out.is_empty();
        let head = h_flex()
            .gap(ui::space::SM)
            .child(
                Checkbox::new(("archive-section", ix))
                    .debug_selector(move || format!("archive-section-{ix}"))
                    .accessibility_label(format!("{name}, {said}"))
                    .label(name.clone())
                    .checked(shown.ticks.sections.contains(&section))
                    .disabled(part.items.is_empty())
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.tick_section(section, *on, cx)
                    })),
            )
            .child(ui::caption(said, cx).id(("archive-said", ix)))
            .child(ui::spacer())
            .children(has_more.then(|| {
                let (label, spoken) = match is_open {
                    true => (t!("archive-hide"), t!("archive-hide-of", name = name)),
                    false => (t!("archive-show"), t!("archive-show-of", name = name)),
                };
                Button::new(("archive-show", ix))
                    .debug_selector(move || format!("archive-show-{ix}"))
                    .xsmall()
                    .ghost()
                    .label(label)
                    .accessibility_label(spoken)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(shown) = this.shown_mut()
                            && !shown.open.remove(&section)
                        {
                            shown.open.insert(section);
                        }
                        cx.notify();
                    }))
            }));
        let details = is_open.then(|| {
            let items: Vec<Div> = part
                .items
                .iter()
                .enumerate()
                .map(|(n, item)| self.item(section, n, item, cx))
                .collect();
            let left = part.left_out.iter().enumerate();
            let muted = cx.theme().muted_foreground;
            let left = left.map(|(n, (what, why))| {
                line(
                    format!("archive-left-{ix}-{n}"),
                    t!(
                        "archive-left-out-item",
                        name = label_of(what),
                        why = why.clone()
                    ),
                )
                .text_color(muted)
            });
            v_flex()
                .pl(ui::space::XL)
                .gap(ui::space::XS)
                .children(items)
                .children(left)
        });
        Some(
            v_flex()
                .gap(ui::space::XS)
                .py(ui::space::XS)
                .child(head)
                .children(details),
        )
    }

    fn item(&self, section: Section, n: usize, item: &Item, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let ix = section as usize;
        let id = |what: &str| format!("archive-{what}-{ix}-{n}");
        let title = match section {
            Section::Settings => label_of(&item.title),
            _ => item.title.clone(),
        };
        let value = |v: &str| match (section, v) {
            (_, "") => t!("archive-empty"),
            (Section::Settings, "true") => t!("archive-on"),
            (Section::Settings, "false") => t!("archive-off"),
            (_, v) => v.to_string(),
        };
        let row = h_flex().items_start().gap(ui::space::SM);
        let name = |text: String| {
            let name = line(id("item"), text);
            div().w(px(230.)).flex_shrink_0().child(name)
        };
        let detail = |text: String| {
            let detail = line(id("detail"), text).text_color(muted);
            div().flex_1().min_w_0().child(detail)
        };
        let shown =
            match &item.change {
                Change::New(what) => {
                    let what = match (section, what.as_str()) {
                        (Section::Templates | Section::Extractors | Section::Themes, "") => {
                            String::new()
                        }
                        (_, what) => value(what),
                    };
                    row.child(name(format!("+ {title}"))).child(detail(what))
                }
                Change::Value { from, to } => {
                    row.child(name(title))
                        .child(detail(format!("{} → {}", value(from), value(to))))
                }
                Change::Fields(changes) => {
                    row.child(name(title))
                        .child(v_flex().flex_1().min_w_0().children(
                            changes.iter().enumerate().map(|(k, c)| {
                                let text =
                                    format!("{}: {} → {}", c.field, value(&c.from), value(&c.to));
                                line(id(&format!("field-{k}")), text).text_color(muted)
                            }),
                        ))
                }
                Change::Text { from, to } => {
                    let (from, to) = (from.clone(), to.clone());
                    let (heading, spoken) = (title.clone(), title.clone());
                    row.child(name(title)).child(
                        Button::new(SharedString::from(id("compare")))
                            .debug_selector(move || format!("archive-compare-{ix}-{n}"))
                            .xsmall()
                            .outline()
                            .label(t!("archive-compare"))
                            .accessibility_label(t!("archive-compare-of", name = spoken))
                            .disabled(self.working.is_some())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let texts = (from.clone(), to.clone());
                                this.compare_texts(heading.clone(), texts.0, texts.1, window, cx)
                            })),
                    )
                }
            };
        let note = item.note.clone();
        v_flex()
            .child(shown)
            .children(note.map(|note| line(id("note"), note).text_color(muted)))
    }

    fn careful(&self, shown: &Shown, cx: &mut Context<Self>) -> Option<Div> {
        let all = &shown.preview.careful;
        if all.is_empty() {
            return None;
        }
        let every = shown.all_careful_ticked();
        let rows: Vec<Div> = all
            .iter()
            .enumerate()
            .map(|(n, c)| self.careful_row(shown, n, c, cx))
            .collect();
        Some(
            v_flex()
                .p(ui::space::MD)
                .gap(ui::space::SM)
                .rounded(ui::radius(cx))
                .border_1()
                .border_color(cx.theme().warning)
                .child(
                    h_flex()
                        .gap(ui::space::SM)
                        .child(ui::named_label(t!("archive-careful")).font_semibold())
                        .child(ui::spacer())
                        .child(
                            Button::new("archive-tick-all")
                                .debug_selector(|| "archive-tick-all".into())
                                .xsmall()
                                .outline()
                                .label(match every {
                                    true => t!("archive-tick-none"),
                                    false => t!("archive-tick-all"),
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tick_all_careful(!every, cx)
                                })),
                        ),
                )
                .child(ui::caption(t!("archive-careful-hint"), cx))
                .children(rows),
        )
    }

    fn careful_row(&self, shown: &Shown, n: usize, c: &Careful, cx: &mut Context<Self>) -> Div {
        let title = careful_title(c);
        let id = c.id.clone();
        let mono = cx.theme().mono_font_family.clone();
        let lines = c.text.lines().enumerate().map(|(k, text)| {
            // An empty line has its height too.
            let text = if text.is_empty() { " " } else { text };
            line(format!("archive-text-{n}-{k}"), text.to_string()).font_family(mono.clone())
        });
        v_flex()
            .gap(ui::space::XS)
            .child(
                Checkbox::new(("archive-careful", n))
                    .debug_selector(move || format!("archive-careful-{n}"))
                    .accessibility_label(format!("{title}, {}", c.text))
                    .label(title)
                    .checked(shown.is_ticked(&c.id))
                    .disabled(!shown.can_tick(&c.id))
                    .on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.tick_careful(&id, *on, cx)),
                    ),
            )
            .child(
                v_flex()
                    .id(("archive-script", n))
                    .ml(ui::space::XL)
                    .max_h(px(SCRIPT_HEIGHT))
                    .overflow_y_scroll()
                    .children(lines),
            )
    }

    fn preview(&self, shown: &Shown, window: &Window, cx: &mut Context<Self>) -> Div {
        let sections: Vec<Div> = shown
            .preview
            .sections
            .iter()
            .filter_map(|part| self.section(shown, part, cx))
            .collect();
        let careful = self.careful(shown, cx);
        let made_by = &shown.archive.made_by;
        let from = match made_by.is_empty() {
            true => self.file.clone(),
            false => t!(
                "archive-from",
                file = self.file.clone(),
                version = made_by.clone()
            ),
        };
        let nothing = shown.preview.careful.is_empty() && with_items(&shown.preview).count() == 0;
        let notes = left_out_lines(&shown.notes, cx);
        let warning = cx.theme().warning;
        let said = shown.said.clone();
        v_flex()
            .gap(ui::space::MD)
            .child(ui::caption(from, cx))
            .children(said.map(|said| Label::new(said).id("archive-said-last").text_color(warning)))
            .children(nothing.then(|| Label::new(t!("archive-nothing-new")).id("archive-nothing")))
            .child(
                v_flex()
                    .id("archive-preview")
                    .track_focus(&self.start)
                    .max_h(scroll_height(window))
                    .overflow_y_scroll()
                    .gap(ui::space::SM)
                    .children(sections)
                    .children(careful)
                    .children(notes),
            )
            .child(ui::caption(t!("archive-nothing-deleted"), cx))
    }

    fn done(&self, report: &Report, window: &Window, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sections = report.sections.iter().enumerate();
        let sections = sections.map(|(n, (section, new, changed))| {
            let counts = [(*new, "archive-added"), (*changed, "archive-changed")];
            let counts = counts.into_iter().filter(|(n, _)| *n > 0);
            let counts: Vec<String> = counts.map(|(n, key)| t!(key, n = n)).collect();
            let text = format!("{}: {}", section_name(*section), counts.join(" · "));
            line(format!("archive-done-{n}"), text)
        });
        let left = report.left_out.iter().enumerate();
        let left = left.map(|(n, (what, why))| {
            line(
                format!("archive-done-left-{n}"),
                t!(
                    "archive-left-out-item",
                    name = label_of(what),
                    why = why.clone()
                ),
            )
            .text_color(muted)
        });
        let nothing = report.sections.is_empty();
        v_flex()
            .gap(ui::space::MD)
            .child(
                Label::new(match nothing {
                    true => t!("archive-done-nothing"),
                    false => t!("archive-done"),
                })
                .id("archive-done"),
            )
            .child(
                v_flex()
                    .id("archive-report")
                    .max_h(scroll_height(window))
                    .overflow_y_scroll()
                    .gap(ui::space::XS)
                    .children(sections)
                    .children(left),
            )
            .children((!nothing).then(|| ui::caption(t!("archive-done-hint"), cx)))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let bar = h_flex()
            // Enter presses the button that has the focus.
            .key_context(CTX_SETTINGS)
            .w_full()
            .gap(ui::space::SM)
            .child(ui::spacer());
        let close = |label: String| {
            Button::new("archive-close")
                .debug_selector(|| "archive-close".into())
                .small()
                .label(label)
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        match &self.state {
            State::Reading => bar.child(close(t!("connections-cancel"))),
            State::Refused(_) => bar.child(close(t!("archive-close")).primary()),
            State::Done { copies, .. } => bar
                .children(copies.clone().map(|folder| {
                    Button::new("archive-copies")
                        .debug_selector(|| "archive-copies".into())
                        .small()
                        .outline()
                        .label(t!("archive-open-folder"))
                        .on_click(move |_, _, cx| cx.reveal_path(&folder))
                }))
                .child(close(t!("archive-close")).primary()),
            State::Shown(shown) => {
                let ticks = shown.ticks();
                let nothing = ticks.sections.is_empty() && ticks.careful.is_empty();
                bar.child(close(t!("connections-cancel"))).child(
                    Button::new("archive-import-go")
                        .debug_selector(|| "archive-import-go".into())
                        .small()
                        .primary()
                        .label(t!("archive-import-go"))
                        .disabled(nothing || self.working.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                )
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn ticks_for_test(&self) -> Option<Ticks> {
        match &self.state {
            State::Shown(shown) => Some(shown.ticks()),
            _ => None,
        }
    }
}

fn careful_title(c: &Careful) -> String {
    let name = c.title.clone();
    match &c.id {
        CarefulId::Tool(_) => t!("archive-careful-tool", name = name),
        CarefulId::Guard | CarefulId::Map => name,
        CarefulId::Connection(_, part) => match part {
            CarefulPart::StartupScript => t!("archive-careful-script", name = name),
            CarefulPart::SessionSets => t!("archive-careful-sets", name = name),
            CarefulPart::PasswordSource => t!("archive-careful-password", name = name),
            CarefulPart::ClientCertificate => t!("archive-careful-certificate", name = name),
            CarefulPart::Options => t!("archive-careful-options", name = name),
        },
    }
}

impl Render for ImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page: AnyElement = match &self.state {
            State::Reading => ui::loading_inline(t!("archive-reading"), cx).into_any_element(),
            State::Refused(why) => v_flex()
                .gap(ui::space::MD)
                .child(ui::caption(self.file.clone(), cx))
                .child(Label::new(t!("archive-not-read", why = why.clone())).id("archive-refused"))
                .into_any_element(),
            State::Shown(shown) => self.preview(shown, window, cx).into_any_element(),
            State::Done { report, .. } => self.done(report, window, cx).into_any_element(),
        };
        div().key_context(CTX_SETTINGS).child(page)
    }
}

pub(super) fn open(
    manager: Entity<ConnectionManager>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ImportDialog> {
    let view = cx.new(|cx| ImportDialog::new(manager, path, window, cx));
    let (shown, content) = (view.downgrade(), view.clone());
    window.open_dialog(cx, move |d, _, cx| {
        let footer = shown.upgrade().map(|d| d.update(cx, |d, cx| d.footer(cx)));
        d.title(t!("archive-import-title"))
            .width(px(WIDTH))
            // Only its buttons act: Enter elsewhere must not import.
            .on_ok(|_, _, _| false)
            .child(content.clone())
            .children(footer.map(|f| f.pt(ui::space::MD)))
    });
    view
}
