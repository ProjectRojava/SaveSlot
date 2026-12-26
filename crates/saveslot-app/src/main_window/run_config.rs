//! From a run configuration to its run (ADR-101): is it still what the user chose, is this its
//! data source, then its script in a tab. The first thing that fails says so, and nothing has run.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Context, Window};
use saveslot_core::run_config::{Place, Script};
use saveslot_store::FileError;
use uuid::Uuid;

use super::MainWindow;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::run_configs::Listed;

/// What to show once the other data source is connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum After {
    File(std::path::PathBuf),
    Configuration(Place, Uuid),
}

impl MainWindow {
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
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert.title(title.clone()).description(why.clone())
            });
            return;
        };
        let here = &self.conns.read(cx).profile;
        if profile.id != here.id {
            let current = here.name.clone();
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
        let source = chosen.profile.as_ref().map(|p| p.name.clone());
        let source = source.unwrap_or_default();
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
        let source = self.conns.read(cx).profile.name.clone();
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
