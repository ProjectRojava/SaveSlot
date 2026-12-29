//! "Run SQL script…" (Phase 13h, RUN-7): pick a SQL file of any size and run it on a session of
//! its own, in the background, with progress by bytes and the failures in the task's log. The
//! runner is `saveslot_transfer::script`; the task lives in [`ToolRuns`].
//!
//! A script writes: a read-only connection refuses it, and a production one needs a confirmation.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div, px,
};
use saveslot_core::tasks::TaskKind;
use saveslot_core::{ConnectionProfile, EnvTag, Secret};
use saveslot_transfer::script::ScriptOptions;

use crate::dump_dialog::{RunJob, ToolJob, ToolRuns};
use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;

pub struct ScriptRequest {
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
}

pub fn request_for(conns: &Entity<ProfileConnections>, db: &str, cx: &App) -> ScriptRequest {
    let (profile, password) = conns.read(cx).connection_params(db);
    ScriptRequest { profile, password }
}

pub struct ScriptDialog {
    req: ScriptRequest,
    path: Entity<InputState>,
    stop_on_error: bool,
    single_transaction: bool,
    production_confirmed: bool,
    error: Option<String>,
    _browse: Option<Task<()>>,
}

impl ScriptDialog {
    pub fn new(req: ScriptRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            req,
            path: cx.new(|cx| InputState::new(window, cx).placeholder("SQL file to run")),
            stop_on_error: true,
            single_transaction: false,
            production_confirmed: false,
            error: None,
            _browse: None,
        }
    }

    pub fn set_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.to_string_lossy().into_owned();
        self.path.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self._browse = Some(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut p))) = rx.await
                && let Some(p) = p.pop()
            {
                this.update_in(cx, |d, window, cx| d.set_path(&p, window, cx))
                    .ok();
            }
        }));
    }

    /// The job, or why it cannot run.
    pub fn job(&self, cx: &App) -> Result<ToolJob, String> {
        let p = &self.req.profile;
        if p.read_only {
            return Err("This connection is read-only, so a script cannot run on it.".into());
        }
        let path = PathBuf::from(self.path.read(cx).value().trim());
        if path.as_os_str().is_empty() {
            return Err("Choose a file first.".into());
        }
        if !path.is_file() {
            return Err(format!("{} is not a file.", path.display()));
        }
        if p.color == EnvTag::Prod && !self.production_confirmed {
            return Err("This is a production connection: confirm the script first.".into());
        }
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Ok(ToolJob {
            kind: TaskKind::Script,
            title: format!("{name} on {}", p.database),
            database: p.database.clone(),
            result: None,
            run: RunJob::Script {
                profile: p.clone(),
                password: self.req.password.clone(),
                path,
                options: ScriptOptions {
                    stop_on_error: self.stop_on_error,
                    single_transaction: self.single_transaction,
                },
            },
        })
    }

    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        let job = self.job(cx)?;
        Ok(ToolRuns::global(cx).update(cx, |r, cx| r.start(job, cx)))
    }
}

fn choice(
    id: &'static str,
    label: &'static str,
    on: bool,
    cx: &mut Context<ScriptDialog>,
    set: impl Fn(&mut ScriptDialog) + 'static,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .selected(on)
        .on_click(cx.listener(move |this, _, _, cx| {
            set(this);
            cx.notify();
        }))
}

#[track_caller]
fn row(label: &'static str) -> gpui_kit::Div {
    h_flex()
        .gap_2()
        .items_start()
        .child(div().w(px(130.)).child(crate::ui::named_label(label)))
}

impl Render for ScriptDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let p = &self.req.profile;
        let mut body = v_flex()
            .gap_2()
            .w_full()
            .child(Label::new(format!(
                "Run a SQL file on {} ({})",
                p.name, p.database
            )))
            .child(
                row("File")
                    .child(div().w(px(440.)).child(Input::new(&self.path)))
                    .child(
                        Button::new("script-browse")
                            .small()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(
                row("On an error").child(
                    h_flex()
                        .gap_1()
                        .child(choice("script-stop", "Stop", self.stop_on_error, cx, |d| {
                            d.stop_on_error = true
                        }))
                        .child(choice(
                            "script-continue",
                            "Continue and log it",
                            !self.stop_on_error,
                            cx,
                            |d| d.stop_on_error = false,
                        )),
                ),
            )
            .child(
                row("").child(
                    Checkbox::new("script-single-tx")
                        .label("Run in a single transaction (all or nothing when it stops)")
                        .checked(self.single_transaction)
                        .on_click(cx.listener(|this, v: &bool, _, cx| {
                            this.single_transaction = *v;
                            cx.notify();
                        })),
                ),
            )
            .child(
                Label::new(
                    "Statements run one by one on a connection of their own; the file is read \
                     as it runs, so its size does not matter. psql commands (\\set, \\i, COPY \
                     FROM stdin) are not run: use Restore… for psql scripts.",
                )
                .text_color(muted)
                .text_size(px(12.)),
            );
        if p.color == EnvTag::Prod {
            body = body.child(
                Checkbox::new("script-prod-ok")
                    .label("This is a production connection: I want to run the script on it")
                    .checked(self.production_confirmed)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.production_confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("script-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("script-go")
                        .small()
                        .primary()
                        .label("Run")
                        .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                            Ok(_) => {
                                window.close_dialog(cx);
                                notify(
                                    window,
                                    cx,
                                    Notice::new(
                                        Severity::Info,
                                        "Script started",
                                        "Progress and failures are in Background tasks.",
                                    ),
                                );
                            }
                            Err(e) => {
                                this.error = Some(e);
                                cx.notify();
                            }
                        })),
                ),
        )
    }
}

pub fn open_script_dialog(
    req: ScriptRequest,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ScriptDialog> {
    let dialog = cx.new(|cx| ScriptDialog::new(req, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Run SQL script").width(px(700.)).child(d2.clone())
    });
    dialog
}

#[cfg(test)]
impl ScriptDialog {
    pub fn set_options_for_test(&mut self, stop_on_error: bool, single_transaction: bool) {
        self.stop_on_error = stop_on_error;
        self.single_transaction = single_transaction;
    }
}
