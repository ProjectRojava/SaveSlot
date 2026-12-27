//! From a run configuration to its run (ADR-101): is it still what the user chose, is this its
//! data source, then its script in a tab. The first thing that fails says so, and nothing has run.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Styled as _, Window, div, px, relative,
};
use saveslot_core::run_config::{Place, Script, SourceRef};
use saveslot_store::{FileError, MAX_TEXT_FILE};
use uuid::Uuid;

use super::MainWindow;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::query_tab::QueryTab;
use crate::run_config_dialog::{self, Start, use_tab_label};
use crate::run_configs::{Listed, RunConfigs, ScriptCopy, TabScript, source_name, source_ref};
use crate::ui;

/// What to show once the other data source is connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    File(std::path::PathBuf),
    Configuration(Place, Uuid),
}

/// The menu of the title bar, from top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MenuRow {
    Heading(String),
    Entry(Box<Listed>),
    /// What was left out of a file.
    Note(String),
    SaveTab,
    Edit,
}

/// `runs`: whether the connection runs statements at all, so that a tab is worth saving.
pub(crate) fn menu_rows(all: &RunConfigs, runs: bool) -> Vec<MenuRow> {
    let mut rows = Vec::new();
    for (place, heading) in [
        (Place::Workspace, t!("run-config-here")),
        (Place::Computer, t!("run-config-computer")),
    ] {
        let entries = all.listed().iter().filter(|l| l.place == place);
        let mut found: Vec<MenuRow> = entries
            .map(|l| MenuRow::Entry(Box::new(l.clone())))
            .collect();
        let notes = all.notes().iter().filter(|(of, _)| *of == place);
        found.extend(notes.map(|(_, note)| MenuRow::Note(note.clone())));
        if !found.is_empty() {
            rows.push(MenuRow::Heading(heading));
            rows.append(&mut found);
        }
    }
    if runs {
        rows.push(MenuRow::SaveTab);
    }
    rows.push(MenuRow::Edit);
    rows
}

/// Wide enough for a reason; a longer text goes on below or ends with an ellipsis.
const MENU_WIDTH: f32 = 380.;

/// The icon of a line, in a column of its own beside the first line of its text.
fn line_icon(icon: IconName, color: Hsla) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .pt(px(3.))
        .child(Icon::new(icon).size_3p5().text_color(color))
}

fn command_item(label: String, icon: IconName, name: &'static str) -> PopupMenuItem {
    let shown = label.clone();
    PopupMenuItem::element(move |_, cx| {
        h_flex()
            .items_start()
            .py(px(4.))
            .gap(ui::space::SM)
            .debug_selector(move || name.into())
            .child(line_icon(icon, cx.theme().muted_foreground))
            .child(shown.clone())
    })
    .accessibility_label(label)
}

fn menu_item(ix: usize, row: MenuRow, main: Entity<MainWindow>) -> PopupMenuItem {
    match row {
        MenuRow::Heading(text) => PopupMenuItem::label(text),
        MenuRow::Note(text) => {
            let shown = text.clone();
            PopupMenuItem::element(move |_, cx| {
                let muted = cx.theme().muted_foreground;
                let text = Label::new(shown.clone()).text_size(ui::text::SM);
                div()
                    .w(px(MENU_WIDTH))
                    .whitespace_normal()
                    .child(text.text_color(muted))
            })
            .accessibility_label(text)
            .disabled(true)
        }
        MenuRow::SaveTab => {
            let label = t!("run-config-save-tab");
            command_item(label, IconName::Plus, "run-config-save-tab").on_click(
                move |_, window, cx| {
                    let main = main.clone();
                    window.defer(cx, move |window, cx| {
                        main.update(cx, |w, cx| w.save_as_configuration(window, cx))
                    });
                },
            )
        }
        MenuRow::Edit => {
            let label = t!("run-config-edit-all");
            command_item(label, IconName::SlidersHorizontal, "run-config-edit-all").on_click(
                move |_, window, cx| {
                    let main = main.clone();
                    window.defer(cx, move |window, cx| {
                        run_config_dialog::open(main, Start::List, window, cx);
                    });
                },
            )
        }
        MenuRow::Entry(l) => {
            let spoken = format!("{}, {}", l.config.name, l.detail());
            let shown = l.clone();
            PopupMenuItem::element(move |_, cx| {
                let theme = cx.theme();
                let (icon, color) = match shown.problem {
                    Some(_) => (IconName::TriangleAlert, theme.warning),
                    None => (IconName::Play, theme.primary),
                };
                let small = |text: String, color| {
                    Label::new(text).text_size(ui::text::SM).text_color(color)
                };
                let source = shown.problem.is_none().then(|| {
                    let source = small(shown.source_name(), theme.muted_foreground);
                    div().max_w(relative(0.45)).truncate().child(source)
                });
                let problem = shown
                    .problem
                    .clone()
                    .map(|why| div().whitespace_normal().child(small(why, color)));
                h_flex()
                    .w(px(MENU_WIDTH))
                    .items_start()
                    .py(px(4.))
                    .gap(ui::space::SM)
                    .debug_selector(move || format!("run-config-entry-{ix}"))
                    .child(line_icon(icon, color))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(shown.config.name.clone()))
                            .children(problem),
                    )
                    .children(source)
            })
            .accessibility_label(spoken)
            .on_click(move |_, window, cx| {
                let (main, l) = (main.clone(), l.clone());
                // Once the menu is gone and the focus is back.
                window.defer(cx, move |window, cx| {
                    main.update(cx, |w, cx| w.run_configuration(&l, window, cx))
                });
            })
        }
    }
}

/// Open the dialog once the main window can be read.
pub(super) fn edit(start: Start, window: &mut Window, cx: &mut Context<MainWindow>) {
    let me = cx.entity();
    window.defer(cx, move |window, cx| {
        run_config_dialog::open(me, start, window, cx);
    });
}

/// What is said before the script of the configurations `used` is deleted.
pub(super) fn will_break(used: &[String]) -> Option<String> {
    const NAMED: usize = 3;
    match used {
        [] => None,
        [one] => Some(t!("run-config-breaks-one", name = one.clone())),
        all => {
            let names = all.iter().take(NAMED).cloned().collect::<Vec<_>>();
            let names = names.join(", ");
            let more = all.len().saturating_sub(NAMED);
            Some(match more {
                0 => t!("run-config-breaks", names = names),
                more => t!("run-config-breaks-more", names = names, count = more),
            })
        }
    }
}

/// What can be done for a configuration that cannot run. Each shows it in the dialog, where nothing
/// is saved unasked.
#[derive(Clone)]
enum Repair {
    Edit,
    ChooseFile,
    Use(TabScript),
}

impl Repair {
    fn start(
        self,
        main: Entity<MainWindow>,
        (place, id): (Place, Uuid),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Once the question is gone, which would else close the new dialog.
        window.defer(cx, move |window, cx| {
            let d = run_config_dialog::open(main, Start::Edit(place, id), window, cx);
            d.update(cx, |d, cx| match self {
                Self::Edit => {}
                Self::ChooseFile => d.browse(window, cx),
                Self::Use(script) => d.use_script(script, window, cx),
            });
        });
    }
}

/// Room for its four buttons in one row, unless a name is long.
const REPAIR_WIDTH: f32 = 600.;

/// What a configuration takes from the tab `q`; the error is why there is nothing to take.
fn script_of(q: &Entity<QueryTab>, title: &str, cx: &App) -> Result<TabScript, String> {
    let q = q.read(cx);
    // One whose file is gone is copied: a configuration of that path could not run.
    if let Some(file) = q.file().filter(|f| f.path.is_file()) {
        return Ok(TabScript::File(file.path.clone()));
    }
    let text = q.text(cx);
    if text.trim().is_empty() {
        return Err(t!("run-config-empty-tab", name = title));
    }
    if text.len() as u64 > MAX_TEXT_FILE {
        return Err(t!("run-config-too-large", file = title));
    }
    Ok(TabScript::Copy(ScriptCopy {
        from: title.to_string(),
        text,
    }))
}

impl MainWindow {
    /// The title bar's button: runs the configuration used last, with the menu beside it. Without
    /// a last one it is the menu, and where nothing runs and there is nothing to choose, nothing.
    pub(super) fn run_configuration_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let configs = self.run_configs.read(cx);
        if configs.listed().is_empty() && !self.conns.read(cx).runs_statements() {
            return None;
        }
        let main = cx.entity();
        let (for_menu, for_refresh) = (main.clone(), self.run_configs.clone());
        let with_menu = move |button: Button| {
            button
                .dropdown_menu_with_anchor(
                    gpui_kit::Anchor::TopRight,
                    move |menu: PopupMenu, _, cx| {
                        let main = for_menu.read(cx);
                        let runs = main.conns.read(cx).runs_statements();
                        let rows = menu_rows(main.run_configs.read(cx), runs);
                        let mut menu = menu.scrollable(true);
                        let mut commands = false;
                        for (ix, row) in rows.into_iter().enumerate() {
                            let command = matches!(row, MenuRow::SaveTab | MenuRow::Edit);
                            let group = matches!(row, MenuRow::Heading(_));
                            if (group || (command && !commands)) && ix > 0 {
                                menu = menu.separator();
                            }
                            commands = command;
                            menu = menu.item(menu_item(ix, row, for_menu.clone()));
                        }
                        menu
                    },
                )
                // Comes before the menu is made, which happens while drawing: there it is too late
                // to read files.
                .on_open_change(move |open, _, cx| {
                    if *open {
                        for_refresh.update(cx, |c, cx| c.refresh(cx));
                    }
                })
        };
        let Some(last) = self.run_configs.read(cx).last().cloned() else {
            let button = with_menu(
                Button::new("tb-run")
                    .debug_selector(|| "title-run-menu".into())
                    .ghost()
                    .small()
                    .icon(IconName::Play)
                    .label(t!("run-config-run"))
                    .dropdown_caret(true)
                    .tooltip(t!("run-config-choose")),
            );
            return Some(button.into_any_element());
        };
        // The bar does not shrink its content: what is left beside the rest of it, for the name.
        let room = (window.viewport_size().width - px(760.)).clamp(px(40.), px(180.));
        let name = last.config.name.clone();
        let tip = t!(
            "run-config-run-tip",
            name = name.clone(),
            source = last.source_name()
        );
        let buttons = h_flex()
            .min_w(px(0.))
            .child(
                Button::new("tb-run-last")
                    .debug_selector(|| "title-run".into())
                    .ghost()
                    .small()
                    .min_w(px(0.))
                    .accessibility_label(t!("run-config-run-named", name = name.clone()))
                    .tooltip(tip)
                    .child(Icon::new(IconName::Play).small().flex_shrink_0())
                    .child(div().min_w(px(0.)).max_w(room).truncate().child(name))
                    .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                        // The second click of a double click is not a second run, nor is it the
                        // title bar's, which would resize the window.
                        cx.stop_propagation();
                        if click.click_count() < 2 {
                            this.run_last_configuration(window, cx);
                        }
                    })),
            )
            .child(with_menu(
                Button::new("tb-run")
                    .debug_selector(|| "title-run-menu".into())
                    .ghost()
                    .small()
                    .icon(IconName::ChevronDown)
                    .accessibility_label(t!("run-config-choose"))
                    .tooltip(t!("run-config-choose")),
            ));
        Some(buttons.into_any_element())
    }

    /// The open tab of the script `path`.
    pub(crate) fn script_tab(&self, path: &Path, cx: &App) -> Option<Entity<QueryTab>> {
        self.tabs
            .get(self.tab_of_file(path, cx)?)?
            .query_view()
            .cloned()
    }

    /// Open the dialog with a new configuration, filled in from the tab in front.
    pub fn save_as_configuration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_without_server(cx) {
            return;
        }
        let tab = self.active.and_then(|ix| self.tabs.get(ix));
        let Some((tab, q)) = tab.and_then(|t| Some((t, t.query_view()?))) else {
            return notify(
                window,
                cx,
                Notice::new(
                    Severity::Info,
                    t!("run-config-no-tab"),
                    t!("run-config-no-tab-body"),
                ),
            );
        };
        let source = source_ref(self.conns.read(cx).profile.id, cx);
        let mut config = q.read(cx).as_configuration(source, cx);
        config.name = match &config.script {
            Script::File(path) => path.file_stem().map(|s| s.to_string_lossy().into_owned()),
            _ => None,
        }
        .unwrap_or_else(|| tab.title.clone());
        let copy = match script_of(q, &tab.title, cx) {
            Ok(TabScript::Copy(copy)) => Some(copy),
            Ok(TabScript::File(_)) => None,
            Err(why) => {
                let notice = Notice::new(Severity::Info, t!("run-config-no-tab"), why);
                return notify(window, cx, notice);
            }
        };
        let start = Start::New(Box::new(config), copy);
        edit(start, window, cx);
    }

    /// Run the one used last, or choose one when there is none.
    pub fn run_last_configuration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.run_configs.read(cx).last().cloned() {
            Some(last) => self.run_configuration(&last, window, cx),
            None => {
                self.open_search(crate::palette::PaletteTab::Configurations, window, cx);
            }
        }
    }

    /// Run `chosen`, as it was listed when the user chose it.
    pub fn run_configuration(
        &mut self,
        chosen: &Listed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Pressed again while the file is being read.
        if self.opening_configuration {
            return;
        }
        let name = chosen.config.name.clone();
        let (place, id) = (chosen.place, chosen.config.id);
        let now = self.run_configs.update(cx, |all, cx| {
            all.refresh(cx);
            all.find(place, id).cloned()
        });
        let source = |l: &Listed| l.profile.as_ref().map(|p| p.id);
        let now = match now {
            Some(now) if now.config == chosen.config && source(&now) == source(chosen) => now,
            now => {
                let why = match now {
                    Some(_) => t!("run-config-changed", name = name),
                    None => t!("run-config-deleted", name = name),
                };
                return self.configuration_did_not_run(why, window, cx);
            }
        };
        let (None, Some(profile), Some(path)) = (&now.problem, &now.profile, now.path.clone())
        else {
            return self.cannot_run(&now, window, cx);
        };
        let here = &self.conns.read(cx).profile;
        if profile.id != here.id {
            let current = source_name(here);
            return self.ask_to_switch(&now, profile.id, current, window, cx);
        }
        self.run_configs
            .update(cx, |all, cx| all.set_last(place, id, cx));
        self.opening_configuration = true;
        cx.spawn_in(window, async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_spawn(async move { saveslot_store::read_text(&path) })
                    .await
            };
            this.update_in(cx, |this, window, cx| {
                this.opening_configuration = false;
                let read = match read {
                    Ok(read) => read,
                    Err(e) => {
                        let file = path.display().to_string();
                        let why = match e {
                            FileError::TooLarge => t!("run-config-too-large", file = file),
                            e => format!("{file}: {e}"),
                        };
                        return this.configuration_did_not_run(why, window, cx);
                    }
                };
                // An open tab runs its own text: the unsaved one, or what is on disk now.
                match this.tab_of_file(&path, cx) {
                    Some(ix) => {
                        if let Some(q) = this.tabs[ix].query_view() {
                            q.update(cx, |q, cx| q.apply_disk(&path, Ok(read), window, cx));
                        }
                    }
                    None => this.open_read_file(path.clone(), Ok(read), window, cx),
                }
                if let Some(ix) = this.tab_of_file(&path, cx) {
                    this.run_in_tab(ix, &now, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    #[cfg(test)]
    pub fn opening_configuration_for_test(&self) -> bool {
        self.opening_configuration
    }

    /// Says why, and offers what can be done about it.
    fn cannot_run(&self, broken: &Listed, window: &mut Window, cx: &mut Context<Self>) {
        let title = t!("run-config-cannot-run", name = broken.config.name.clone());
        let mut why = broken.problem.clone().unwrap_or_default();
        let mut ways = vec![(
            "run-config-repair-edit",
            t!("run-config-edit"),
            Repair::Edit,
        )];
        if broken.script_missing {
            let hint = match broken.path {
                Some(_) => t!("run-config-repair"),
                None => t!("run-config-repair-none"),
            };
            why = format!("{why} {hint}");
            let label = t!("run-config-choose-file");
            ways.push(("run-config-repair-file", label, Repair::ChooseFile));
            if let Some((name, script)) = self.script_in_front(broken.config.source, cx) {
                let label = use_tab_label(&name);
                ways.push(("run-config-repair-tab", label, Repair::Use(script)));
            }
        }
        let at = (broken.place, broken.config.id);
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let last = ways.len() - 1;
            let buttons = ways.iter().enumerate().map(|(ix, (id, label, repair))| {
                let (id, repair, me) = (*id, repair.clone(), me.clone());
                Button::new(id)
                    .debug_selector(move || id.into())
                    .label(label.clone())
                    .when(ix == last, |b| b.primary())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        repair.clone().start(me.clone(), at, window, cx);
                    })
            });
            let cancel = Button::new("run-config-repair-cancel")
                .label(t!("run-config-cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx));
            // The key context leaves Enter to the button that has the focus (ADR-013).
            let footer = h_flex()
                .key_context("AlertDialogButtons")
                .flex_wrap()
                .justify_end()
                .gap(ui::space::SM)
                .child(cancel)
                .children(buttons);
            alert
                .width(px(REPAIR_WIDTH))
                .title(title.clone())
                .description(why.clone())
                .footer(footer)
        });
    }

    /// The tab in front with what a configuration of `source` can take from it.
    pub(crate) fn script_in_front(
        &self,
        source: SourceRef,
        cx: &App,
    ) -> Option<(String, TabScript)> {
        if source != source_ref(self.conns.read(cx).profile.id, cx) {
            return None;
        }
        let tab = self.tabs.get(self.active?)?;
        let script = script_of(tab.query_view()?, &tab.title, cx).ok()?;
        Some((tab.title.clone(), script))
    }

    fn run_in_tab(
        &mut self,
        ix: usize,
        chosen: &Listed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_tab(ix, cx);
        if let Some(q) = self.tabs.get(ix).and_then(super::MainTab::query_view) {
            q.clone().update(cx, |q, cx| {
                q.run_configured(&chosen.config, chosen.place, window, cx)
            });
        }
    }

    fn configuration_did_not_run(&self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        notify(
            window,
            cx,
            Notice::new(Severity::Warning, t!("run-config-not-run"), why),
        );
    }

    fn ask_to_switch(
        &self,
        chosen: &Listed,
        profile: Uuid,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = chosen.source_name();
        let name = chosen.config.name.clone();
        let title = t!("run-config-elsewhere", name = name, source = source.clone());
        let body = t!("run-config-elsewhere-body", current = current);
        let ok = t!("file-switch-source", name = source);
        let after = After::Configuration(chosen.place, chosen.config.id);
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, after) = (me.clone(), after.clone());
            alert
                .title(title.clone())
                .description(body.clone())
                .ok_text(ok.clone())
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (me, after) = (me.clone(), after.clone());
                    // Once this dialog is gone: the next one may ask about unsaved work.
                    window.defer(cx, move |window, cx| {
                        me.update(cx, |w, cx| {
                            w.disconnect_to(Some((profile, after)), true, window, cx)
                        });
                    });
                    true
                })
        });
    }

    /// The switch the user asked for is done. Shows the script and runs nothing: whether it runs
    /// here is for the user to say.
    pub fn show_configuration(
        &mut self,
        place: Place,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chosen) = self.run_configs.read(cx).find(place, id).cloned() else {
            return;
        };
        self.run_configs
            .update(cx, |all, cx| all.set_last(place, id, cx));
        if let Some(path) = &chosen.path {
            self.open_file(path.clone(), window, cx);
        }
        let source = source_name(&self.conns.read(cx).profile);
        notify(
            window,
            cx,
            Notice::new(
                Severity::Info,
                t!("run-config-switched", source = source),
                t!("run-config-switched-body", name = chosen.config.name),
            ),
        );
    }
}
