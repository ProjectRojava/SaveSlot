//! The export: which parts go into the file. Nothing is written if one of them holds a secret.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Task,
    Window, px,
};
use saveslot_core::archive::Section;
use saveslot_store::{ExportError, default_export_dir};

use super::{
    WIDTH, assurance, left_out_lines, read_setup, scroll_height, section_mark, section_name,
};
use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::ui;

const FILE_NAME: &str = "saveslot-settings.toml";

pub(crate) struct ExportDialog {
    /// How many items each part has; empty until the files are read.
    counts: BTreeMap<Section, usize>,
    /// What cannot be exported.
    problems: Vec<String>,
    ticked: BTreeSet<Section>,
    /// Why nothing was exported.
    failed: Option<String>,
    /// Reads or writes.
    working: Option<Task<()>>,
    /// The start of the list.
    start: FocusHandle,
}

impl ExportDialog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.global::<AppState>().store.clone();
        let reading = cx.spawn_in(window, async move |this, cx| {
            let (counts, problems) = cx
                .background_spawn(async move {
                    let setup = read_setup(&store);
                    let all = setup.archive(&BTreeSet::from(Section::ALL));
                    let counts: BTreeMap<_, _> = Section::ALL
                        .into_iter()
                        .map(|s| (s, all.count(s)))
                        .collect();
                    let problems = setup.problems().iter().map(|(_, why)| why.clone());
                    (counts, problems.collect())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                window.focus(&this.start, cx);
                this.ticked = counts
                    .iter()
                    .filter(|(_, n)| **n > 0)
                    .map(|(s, _)| *s)
                    .collect();
                this.counts = counts;
                this.problems = problems;
                this.working = None;
                cx.notify();
            })
            .ok();
        });
        Self {
            counts: BTreeMap::new(),
            problems: Vec::new(),
            ticked: BTreeSet::new(),
            failed: None,
            working: Some(reading),
            start: cx.focus_handle(),
        }
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_new_path(&default_export_dir(), Some(FILE_NAME));
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let path = picked.await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                if let Ok(Ok(Some(path))) = path {
                    this.export_to(path, window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn export_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let store = cx.global::<AppState>().store.clone();
        let ticked = self.ticked.clone();
        self.failed = None;
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let (path, done) = cx
                .background_spawn(async move {
                    // Read again: a secret may have been taken out of a file meanwhile.
                    let archive = read_setup(&store).archive(&ticked);
                    let done = store.export_archive(&path, &archive);
                    (path, done)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                match done {
                    Ok(()) => {
                        window.close_dialog(cx);
                        let shown = path.display().to_string();
                        let notice = Notice::new(Severity::Success, t!("archive-exported"), shown)
                            .with_action(t!("archive-open-folder"), move |_, cx| {
                                cx.reveal_path(&path)
                            });
                        notify(window, cx, notice);
                    }
                    Err(ExportError::Secret(found)) => {
                        this.failed = Some(t!(
                            "archive-secret",
                            item = found.item,
                            what = found.what,
                            section = section_name(found.section)
                        ));
                    }
                    Err(e) => this.failed = Some(t!("archive-not-exported", why = e.to_string())),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn row(&self, section: Section, count: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = section_name(section);
        let said = t!("archive-items", n = count);
        let ix = section as usize;
        h_flex()
            // Rows say the same of their section.
            .id(("archive-export-row", ix))
            .gap(ui::space::MD)
            .child(
                Checkbox::new(("archive-export", ix))
                    .debug_selector(move || format!("archive-export-{ix}"))
                    .accessibility_label(format!("{name}, {said}"))
                    .checked(self.ticked.contains(&section))
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        match on {
                            true => this.ticked.insert(section),
                            false => this.ticked.remove(&section),
                        };
                        cx.notify();
                    })),
            )
            .child(section_mark(section, cx))
            .child(ui::named_label(name))
            .child(ui::spacer())
            .child(ui::caption(said, cx))
    }

    /// The parts that would have no row of their own to tick, in one sentence.
    fn nothing_own(&self) -> Option<String> {
        let empty = self.counts.iter().filter(|(_, n)| **n == 0);
        let mut names: Vec<String> = empty.map(|(s, _)| section_name(*s)).collect();
        let last = names.pop()?;
        let names = match names.is_empty() {
            true => last,
            false => t!("archive-list", first = names.join(", "), last = last),
        };
        Some(t!("archive-nothing-own", names = names))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let all = self.counts.values().filter(|n| **n > 0).count();
        let chosen = t!("archive-chosen", n = self.ticked.len(), all = all);
        ui::dialog_footer(cx)
            // Enter presses the button that has the focus.
            .key_context(CTX_SETTINGS)
            .children((all > 0).then(|| ui::caption(chosen, cx)))
            .child(ui::spacer())
            .child(
                Button::new("archive-export-cancel")
                    .small()
                    .outline()
                    .label(t!("connections-cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("archive-export-go")
                    .debug_selector(|| "archive-export-go".into())
                    .small()
                    .primary()
                    .label(t!("archive-export-go"))
                    .disabled(self.ticked.is_empty() || self.working.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx))),
            )
    }
}

impl Render for ExportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<Stateful<Div>> = self
            .counts
            .clone()
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(section, count)| self.row(section, count, cx))
            .collect();
        let rows =
            (!rows.is_empty()).then(|| ui::panel(cx).flex_shrink_0().children(ui::rows(rows, cx)));
        let problems = left_out_lines(&self.problems, cx);
        let failed = self.failed.clone().map(|why| {
            ui::message(
                Severity::Error,
                t!("archive-nothing-exported"),
                Some(why),
                cx,
            )
        });
        v_flex()
            .key_context(CTX_SETTINGS)
            .gap(ui::space::MD)
            .child(ui::caption(t!("archive-choose"), cx))
            .children(failed)
            .children(
                self.counts
                    .is_empty()
                    .then(|| ui::loading_inline(t!("archive-reading"), cx)),
            )
            .child(
                v_flex()
                    .id("archive-export-list")
                    .track_focus(&self.start)
                    .max_h(scroll_height(window))
                    .overflow_y_scroll()
                    .gap(ui::space::MD)
                    .children(rows)
                    .children(self.nothing_own().map(|text| ui::caption(text, cx)))
                    .children(problems),
            )
            .child(assurance(IconName::Lock, t!("archive-holds"), cx))
    }
}

pub(super) fn open(window: &mut Window, cx: &mut App) -> Entity<ExportDialog> {
    let view = cx.new(|cx| ExportDialog::new(window, cx));
    let (shown, content) = (view.downgrade(), view.clone());
    window.open_dialog(cx, move |d, _, cx| {
        let footer = shown.upgrade().map(|d| d.update(cx, |d, cx| d.footer(cx)));
        d.title(t!("archive-export-title"))
            .width(px(WIDTH * 0.7))
            // Only its buttons act.
            .on_ok(|_, _, _| false)
            .child(content.clone())
            .children(footer.map(|f| f.mt(ui::space::MD)))
    });
    view
}
