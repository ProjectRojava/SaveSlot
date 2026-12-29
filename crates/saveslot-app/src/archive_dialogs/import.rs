//! The import: what a file would add and change, what of it needs a look first, and after it what
//! was done. Nothing changes before **Import**.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use saveslot_core::archive::{Archive, ArchiveError, CarefulPart, Section};
use saveslot_core::text_diff::diff_text;
use saveslot_store::{
    Careful, CarefulId, Change, ImportError, Item, Preview, ReadArchiveError, Report,
    SectionPreview, Setup, Ticks, compare, merged,
};

use super::{
    WIDTH, assurance, judge, left_out_lines, line, read_setup, scroll_height, section_mark,
    section_name, sentence, setup_changed,
};
use crate::connection_manager::ConnectionManager;
use crate::diff_view::DiffView;
use crate::history_view::editor_form;
use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::notify::Severity;
use crate::settings_view::label_of;
use crate::state::AppState;
use crate::{theme, ui};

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
    /// Why the file cannot be used, and what to do.
    Refused {
        title: String,
        why: String,
    },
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

/// One line about something of a part: its name, what happens to it, and the particulars.
fn item_row(name: Label, what: Option<(String, Hsla)>, detail: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .items_start()
        .gap(ui::space::SM)
        .child(div().w(px(200.)).flex_shrink_0().child(name))
        .children(what.map(|(text, color)| {
            div()
                .w(px(74.))
                .flex_shrink_0()
                .child(h_flex().child(ui::badge(text, color, cx)))
        }))
        .child(div().flex_1().min_w_0().child(detail))
}

impl ImportDialog {
    fn new(
        manager: Entity<ConnectionManager>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            manager,
            file: String::new(),
            state: State::Reading,
            working: None,
            start: cx.focus_handle(),
        };
        this.read(path, window, cx);
        this
    }

    fn read(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let store = cx.global::<AppState>().store.clone();
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        self.file = file.into_owned();
        self.state = State::Reading;
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let (archive, notes) = store.read_archive(&path)?;
                    let setup = read_setup(&store);
                    let preview = compare(&archive, &setup, &judge);
                    Ok::<_, ReadArchiveError>(Shown::new(Arc::new(archive), notes, setup, preview))
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                window.focus(&this.start, cx);
                this.state = match read {
                    Ok(shown) => State::Shown(Box::new(shown)),
                    Err(e) => refused(&e),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// After a file that cannot be used.
    fn choose_another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = picked.await
                && let Some(path) = paths.pop()
            {
                this.update_in(cx, |this, window, cx| this.read(path, window, cx))
                    .ok();
            }
        }));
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
        let is_off = part.items.is_empty();
        let muted = cx.theme().muted_foreground;
        let head = h_flex()
            .gap(ui::space::MD)
            .child(
                Checkbox::new(("archive-section", ix))
                    .debug_selector(move || format!("archive-section-{ix}"))
                    .accessibility_label(format!("{name}, {said}"))
                    .checked(shown.ticks.sections.contains(&section))
                    .disabled(is_off)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.tick_section(section, *on, cx)
                    })),
            )
            .child(section_mark(section, cx))
            .child(
                ui::named_label(name.clone())
                    .font_semibold()
                    .when(is_off, |el| el.text_color(muted)),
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
            let left = part.left_out.iter().enumerate().map(|(n, (what, why))| {
                let id = |of: &str| format!("archive-left-{of}-{ix}-{n}");
                let title = item_title(section, what);
                item_row(
                    line(id("name"), title).text_color(muted),
                    Some((t!("archive-left-out-title"), muted)),
                    line(id("why"), sentence(why)).text_color(muted),
                    cx,
                )
            });
            v_flex()
                // Below the name of the part.
                .pl(px(64.))
                .gap(ui::space::XS)
                .children(items)
                .children(left)
        });
        Some(v_flex().gap(ui::space::SM).child(head).children(details))
    }

    fn item(&self, section: Section, n: usize, item: &Item, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let ix = section as usize;
        let id = |what: &str| format!("archive-{what}-{ix}-{n}");
        let title = item_title(section, &item.title);
        let value = |v: &str| match (section, v) {
            (_, "") => t!("archive-empty"),
            (Section::Settings, "true") => t!("archive-on"),
            (Section::Settings, "false") => t!("archive-off"),
            (_, v) => v.to_string(),
        };
        let theme = cx.theme();
        let new = Some((t!("archive-item-new"), theme.success));
        let changed = Some((t!("archive-item-changed"), theme.warning));
        let name = line(id("item"), title.clone());
        let detail = |text: String| line(id("detail"), text);
        let shown = match &item.change {
            Change::New(what) => {
                let what = match (section, what.as_str()) {
                    (Section::Templates | Section::Extractors | Section::Themes, "") => {
                        String::new()
                    }
                    (_, what) => value(what),
                };
                item_row(name, new, detail(what), cx)
            }
            Change::Value { from, to } => {
                let text = format!("{} → {}", value(from), value(to));
                item_row(name, changed, detail(text), cx)
            }
            Change::Fields(changes) => {
                let fields = changes.iter().enumerate().map(|(k, c)| {
                    let text = format!("{}: {} → {}", c.field, value(&c.from), value(&c.to));
                    line(id(&format!("field-{k}")), text)
                });
                item_row(name, changed, v_flex().children(fields), cx)
            }
            Change::Text { from, to } => {
                let (from, to) = (from.clone(), to.clone());
                let spoken = title.clone();
                let compare = Button::new(SharedString::from(id("compare")))
                    .debug_selector(move || format!("archive-compare-{ix}-{n}"))
                    .xsmall()
                    .outline()
                    .label(t!("archive-compare"))
                    .accessibility_label(t!("archive-compare-of", name = spoken))
                    .disabled(self.working.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let texts = (from.clone(), to.clone());
                        this.compare_texts(title.clone(), texts.0, texts.1, window, cx)
                    }));
                item_row(name, changed, h_flex().child(compare), cx)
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
        let warning = cx.theme().warning;
        let head = ui::panel_head(cx)
            .items_start()
            .border_color(theme::edge(warning, 0.6, cx))
            .bg(theme::tint(warning, 0.10, cx))
            .text_color(cx.theme().foreground)
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size_4()
                    .mt(px(2.))
                    .flex_shrink_0()
                    .text_color(warning),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(ui::named_label(t!("archive-careful")).font_semibold())
                    .child(ui::caption(t!("archive-careful-hint"), cx)),
            )
            .child(
                Button::new("archive-tick-all")
                    .debug_selector(|| "archive-tick-all".into())
                    .xsmall()
                    .outline()
                    .label(match every {
                        true => t!("archive-tick-none"),
                        false => t!("archive-tick-all"),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.tick_all_careful(!every, cx))),
            );
        Some(
            ui::panel(cx)
                .flex_shrink_0()
                .border_color(theme::edge(warning, 0.6, cx))
                .child(head)
                .children(ui::rows(rows, cx)),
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
                    .px(ui::space::SM)
                    .py(ui::space::XS)
                    .rounded(ui::radius(cx))
                    .bg(cx.theme().muted)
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
        let made_by =
            (!made_by.is_empty()).then(|| t!("archive-made-by", version = made_by.clone()));
        let sections = (!sections.is_empty()).then(|| {
            ui::panel(cx)
                .flex_shrink_0()
                .children(ui::rows(sections, cx))
        });
        let nothing = shown.preview.careful.is_empty() && with_items(&shown.preview).count() == 0;
        let notes = left_out_lines(&shown.notes, cx);
        let said = shown.said.clone();
        v_flex()
            .gap(ui::space::MD)
            .child(self.source(made_by, cx))
            .children(said.map(|said| ui::message(Severity::Warning, said, None, cx)))
            .children(
                nothing.then(|| ui::message(Severity::Info, t!("archive-nothing-new"), None, cx)),
            )
            .child(
                v_flex()
                    .id("archive-preview")
                    .track_focus(&self.start)
                    .max_h(scroll_height(window))
                    .overflow_y_scroll()
                    .gap(ui::space::MD)
                    .children(sections)
                    .children(careful)
                    .children(notes),
            )
            .child(assurance(
                IconName::ShieldCheck,
                t!("archive-nothing-deleted"),
                cx,
            ))
    }

    /// The file all of this is about.
    fn source(&self, made_by: Option<String>, cx: &App) -> Div {
        h_flex()
            .gap(ui::space::SM)
            .child(
                Icon::new(IconName::FileText)
                    .size_4()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                Label::new(self.file.clone())
                    .id("archive-file")
                    .font_semibold(),
            )
            .children(made_by.map(|text| ui::caption(text, cx)))
    }

    fn done(&self, report: &Report, window: &Window, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sections = report.sections.iter().map(|(section, new, changed)| {
            let counts = [(*new, "archive-added"), (*changed, "archive-changed")];
            let counts = counts.into_iter().filter(|(n, _)| *n > 0);
            let counts: Vec<String> = counts.map(|(n, key)| t!(key, n = n)).collect();
            let (name, counts) = (section_name(*section), counts.join(" · "));
            let id = format!("archive-done-{}", *section as usize);
            h_flex()
                .gap(ui::space::MD)
                .child(section_mark(*section, cx))
                .child(line(id, name))
                .child(ui::spacer())
                .child(ui::caption(counts, cx).id(("archive-done-count", *section as usize)))
        });
        let sections: Vec<Div> = sections.collect();
        let left = report.left_out.iter().enumerate();
        let left = left.map(|(n, (what, why))| {
            let id = |of: &str| format!("archive-done-left-{of}-{n}");
            item_row(
                line(id("name"), label_of(what)),
                None,
                line(id("why"), sentence(why)).text_color(muted),
                cx,
            )
        });
        let left: Vec<Div> = left.collect();
        let group = |title: String, rows: Vec<Div>| {
            (!rows.is_empty()).then(|| {
                ui::panel(cx)
                    .flex_shrink_0()
                    .child(ui::panel_head(cx).child(ui::named_label(title)))
                    .children(ui::rows(rows, cx))
            })
        };
        let message = match sections.is_empty() {
            true => ui::message(Severity::Info, t!("archive-done-nothing"), None, cx),
            false => ui::message(
                Severity::Success,
                t!("archive-done"),
                Some(t!("archive-done-hint")),
                cx,
            ),
        };
        v_flex().gap(ui::space::MD).child(message).child(
            v_flex()
                .id("archive-report")
                .max_h(scroll_height(window))
                .overflow_y_scroll()
                .gap(ui::space::MD)
                .children(group(t!("archive-taken-over"), sections))
                .children(group(t!("archive-left-out-title"), left)),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let bar = ui::dialog_footer(cx)
            // Enter presses the button that has the focus.
            .key_context(CTX_SETTINGS)
            .child(ui::spacer());
        let close = |label: String| {
            Button::new("archive-close")
                .debug_selector(|| "archive-close".into())
                .small()
                .label(label)
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        match &self.state {
            State::Reading => bar.child(close(t!("connections-cancel")).outline()),
            State::Refused { .. } => bar
                .child(
                    Button::new("archive-other-file")
                        .debug_selector(|| "archive-other-file".into())
                        .small()
                        .outline()
                        .icon(IconName::FolderOpen)
                        .label(t!("archive-other-file"))
                        .on_click(cx.listener(|this, _, w, cx| this.choose_another(w, cx))),
                )
                .child(close(t!("archive-close")).primary()),
            State::Done { copies, .. } => bar
                .children(copies.clone().map(|folder| {
                    Button::new("archive-copies")
                        .debug_selector(|| "archive-copies".into())
                        .small()
                        .outline()
                        .icon(IconName::FolderOpen)
                        .label(t!("archive-open-folder"))
                        .on_click(move |_, _, cx| cx.reveal_path(&folder))
                }))
                .child(close(t!("archive-close")).primary()),
            State::Shown(shown) => {
                let ticks = shown.ticks();
                let nothing = ticks.sections.is_empty() && ticks.careful.is_empty();
                bar.child(close(t!("connections-cancel")).outline()).child(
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

fn refused(error: &ReadArchiveError) -> State {
    let version = env!("CARGO_PKG_VERSION");
    match error {
        ReadArchiveError::Archive(ArchiveError::Newer { needs }) => State::Refused {
            title: t!("archive-newer"),
            why: match needs {
                Some(needs) => {
                    t!(
                        "archive-newer-needs",
                        needs = needs.clone(),
                        version = version
                    )
                }
                None => t!("archive-newer-update", version = version),
            },
        },
        e => State::Refused {
            title: t!("archive-not-read"),
            why: format!("{}.", sentence(&e.to_string())),
        },
    }
}

/// What an item is called: by the Settings window if it is there, and in words, not by its key.
fn item_title(section: Section, title: &str) -> String {
    match section {
        Section::Settings => label_of(title),
        Section::CodeStyle => sentence(&title.replace('_', " ")),
        _ => title.to_owned(),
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
            State::Refused { title, why } => v_flex()
                .gap(ui::space::MD)
                .child(self.source(None, cx))
                .child(ui::message(
                    Severity::Warning,
                    title.clone(),
                    Some(why.clone()),
                    cx,
                ))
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
            .children(footer.map(|f| f.mt(ui::space::MD)))
    });
    view
}
