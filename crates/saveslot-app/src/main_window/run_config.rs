//! From a run configuration to its run (ADR-101): is it still what the user chose, is this its
//! data source, then its script in a tab. The first thing that fails says so, and nothing has run.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Styled as _, Window, div, px,
};
use saveslot_core::run_config::{Place, Script, SourceRef};
use saveslot_store::FileError;
use uuid::Uuid;

use super::MainWindow;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::query_tab::QueryTab;
use crate::run_config_dialog::{self, Start};
use crate::run_configs::{Listed, RunConfigs, source_name, source_ref};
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

fn command_item(label: String, name: &'static str) -> PopupMenuItem {
    let shown = label.clone();
    PopupMenuItem::element(move |_, _| {
        div()
            .debug_selector(move || name.into())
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
            command_item(label, "run-config-save-tab").on_click(move |_, window, cx| {
                let main = main.clone();
                window.defer(cx, move |window, cx| {
                    main.update(cx, |w, cx| w.save_as_configuration(window, cx))
                });
            })
        }
        MenuRow::Edit => {
            let label = t!("run-config-edit-all");
            command_item(label, "run-config-edit-all").on_click(move |_, window, cx| {
                let main = main.clone();
                window.defer(cx, move |window, cx| {
                    run_config_dialog::open(main, Start::List, window, cx);
                });
            })
        }
        MenuRow::Entry(l) => {
            let spoken = format!("{}, {}", l.config.name, l.detail());
            let icon = if l.problem.is_some() {
                IconName::TriangleAlert
            } else {
                IconName::Play
            };
            let shown = l.clone();
            PopupMenuItem::element(move |_, cx| {
                let theme = cx.theme();
                let color = if shown.problem.is_some() {
                    theme.warning
                } else {
                    theme.muted_foreground
                };
                let detail = Label::new(shown.detail()).text_size(ui::text::SM);
                v_flex()
                    .w(px(MENU_WIDTH))
                    .py(px(2.))
                    .debug_selector(move || format!("run-config-entry-{ix}"))
                    .child(div().truncate().child(shown.config.name.clone()))
                    .child(div().whitespace_normal().child(detail.text_color(color)))
            })
            .icon(icon)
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

impl MainWindow {
    /// The title bar's button: runs the configuration used last, with the menu beside it. Without
    /// a last one it is the menu.
    pub(super) fn run_configuration_button(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                            if command && !commands && ix > 0 {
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
            return with_menu(
                Button::new("tb-run")
                    .debug_selector(|| "title-run-menu".into())
                    .ghost()
                    .small()
                    .icon(IconName::Play)
                    .label(t!("run-config-run"))
                    .dropdown_caret(true)
                    .tooltip(t!("run-config-choose")),
            )
            .into_any_element();
        };
        // The bar does not shrink its content: what is left beside the rest of it, for the name.
        let room = (window.viewport_size().width - px(760.)).clamp(px(40.), px(180.));
        let name = last.config.name.clone();
        let tip = t!(
            "run-config-run-tip",
            name = name.clone(),
            source = last.source_name()
        );
        h_flex()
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
            ))
            .into_any_element()
    }

    /// The open tab `script` runs in, for a configuration of `source`.
    pub(crate) fn script_tab(
        &self,
        script: &Script,
        source: SourceRef,
        cx: &App,
    ) -> Option<Entity<QueryTab>> {
        let ix = match script {
            Script::File(path) => self.tab_of_file(path, cx),
            // Another connection has its own console of this number.
            Script::Console(slot) if source == source_ref(self.conns.read(cx).profile.id, cx) => {
                self.tabs.iter().position(|t| t.draft_slot == Some(*slot))
            }
            _ => None,
        };
        self.tabs.get(ix?)?.query_view().cloned()
    }

    pub(crate) fn title_of(&self, q: &Entity<QueryTab>) -> Option<String> {
        let tab = self.tabs.iter().find(|t| t.query_view() == Some(q))?;
        Some(tab.title.clone())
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
        if let Some(slot) = tab.draft_slot {
            config.script = Script::Console(slot);
        }
        let start = Start::New(Box::new(config));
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
        let (None, Some(profile)) = (&now.problem, &now.profile) else {
            let title = t!("run-config-cannot-run", name = name);
            let why = now.problem.unwrap_or_default();
            let me = cx.entity();
            window.open_alert_dialog(cx, move |alert, _, _| {
                let me = me.clone();
                alert
                    .title(title.clone())
                    .description(why.clone())
                    .ok_text(t!("run-config-edit"))
                    .show_cancel(true)
                    .on_ok(move |_, window, cx| {
                        let me = me.clone();
                        // Once this one is gone, which would else close the new one.
                        window.defer(cx, move |window, cx| {
                            run_config_dialog::open(me, Start::Edit(place, id), window, cx);
                        });
                        true
                    })
            });
            return;
        };
        let here = &self.conns.read(cx).profile;
        if profile.id != here.id {
            let current = source_name(here);
            return self.ask_to_switch(&now, profile.id, current, window, cx);
        }
        self.run_configs
            .update(cx, |all, cx| all.set_last(place, id, cx));
        let Some(path) = now.path.clone() else {
            return self.run_console(&now, window, cx);
        };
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

    fn run_console(&mut self, chosen: &Listed, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab_of_console(chosen) {
            Some(ix) => self.run_in_tab(ix, chosen, window, cx),
            None => self.configuration_did_not_run(t!("run-config-console-gone"), window, cx),
        }
    }

    fn tab_of_console(&self, chosen: &Listed) -> Option<usize> {
        let Script::Console(slot) = chosen.config.script else {
            return None;
        };
        self.tabs.iter().position(|t| t.draft_slot == Some(slot))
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
        match &chosen.path {
            Some(path) => self.open_file(path.clone(), window, cx),
            None => {
                if let Some(ix) = self.tab_of_console(&chosen) {
                    self.select_tab(ix, cx);
                }
            }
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
