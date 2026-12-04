//! Connection manager screen: profile list, side-panel form, test/connect with spinner + cancel.
//! Also hosts the design §6.1 async pattern demo.

use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::{ConnectionProfile, CoreError, Secret};
use saveslot_pg::SessionHandle;
use uuid::Uuid;

use crate::actions::*;
use crate::connect::{describe_failure, success_summary};
use crate::connection_form::{ConnectionForm, FormEvent};
use crate::keymap::CTX_CONNECTION_MANAGER;
use crate::state::AppState;
use crate::theme::{env_color, env_label, is_dark};

/// Emitted when a connection is open and the workspace should take over.
pub enum ManagerEvent {
    Opened {
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
    },
}

impl EventEmitter<ManagerEvent> for ConnectionManager {}

struct Failure {
    title: SharedString,
    hint: SharedString,
    details: SharedString,
    show_details: bool,
}

pub struct ConnectionManager {
    pub profiles: Vec<ConnectionProfile>,
    pub selected: Option<usize>,
    form: Option<Entity<ConnectionForm>>,
    form_sub: Option<Subscription>,
    /// Name of the profile being connected to (spinner + Cancel).
    pub connecting: Option<String>,
    connect_task: Option<Task<()>>,
    /// Looking up a password in `.pgpass`, an environment variable or a command.
    resolve_task: Option<Task<()>>,
    test_task: Option<Task<()>>,
    failure: Option<Failure>,
    /// Notice from loading `connections.toml` (e.g. a corrupt file was quarantined).
    pub load_notice: Option<String>,
    focus: FocusHandle,
    pub demo_status: String,
    /// In-flight async demo. Replacing it drops (cancels) the superseded task.
    demo_task: Option<Task<()>>,
}

impl ConnectionManager {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let loaded = cx.global::<AppState>().store.load_connections();
        let mut this = Self {
            profiles: loaded.profiles,
            selected: None,
            form: None,
            form_sub: None,
            connecting: None,
            connect_task: None,
            resolve_task: None,
            test_task: None,
            failure: None,
            load_notice: loaded.notice,
            focus: cx.focus_handle(),
            demo_status: "idle".into(),
            demo_task: None,
        };
        this.sort_by_last_used(cx);
        this.selected = (!this.profiles.is_empty()).then_some(0);
        this
    }

    fn sort_by_last_used(&mut self, cx: &mut Context<Self>) {
        let st = cx.global::<AppState>();
        self.profiles
            .sort_by_key(|p| std::cmp::Reverse(st.last_used(p.id)));
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = cx
            .global::<AppState>()
            .store
            .save_connections(&self.profiles)
        {
            tracing::error!(error = %e, "could not save connections.toml");
            self.failure = Some(Failure {
                title: "Could not save connections".into(),
                hint: "Your changes are only kept until you quit.".into(),
                details: e.to_string().into(),
                show_details: false,
            });
        }
    }

    pub fn selected_profile(&self) -> Option<&ConnectionProfile> {
        self.selected.and_then(|i| self.profiles.get(i))
    }

    // ---- form ------------------------------------------------------------------------------

    fn open_form(
        &mut self,
        profile: Option<ConnectionProfile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let persistent = cx.global::<AppState>().keychain_persistent;
        let form = cx.new(|cx| ConnectionForm::new(profile, persistent, window, cx));
        self.form_sub = Some(cx.subscribe_in(&form, window, Self::on_form_event));
        self.form = Some(form);
        cx.notify();
    }

    pub fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(None, window, cx);
    }

    pub fn edit_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.selected_profile().cloned() {
            self.open_form(Some(p), window, cx);
        }
    }

    #[cfg(test)]
    pub fn form(&self) -> Option<Entity<ConnectionForm>> {
        self.form.clone()
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        self.form_sub = None;
        self.test_task = None;
        cx.notify();
    }

    fn on_form_event(
        &mut self,
        _: &Entity<ConnectionForm>,
        ev: &FormEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FormEvent::Cancel => self.close_form(cx),
            FormEvent::Save {
                profile,
                password,
                save_password,
            } => {
                self.save_profile(profile.clone(), password.clone(), *save_password, cx);
                self.close_form(cx);
                window.focus(&self.focus, cx);
            }
            FormEvent::Test { profile, password } => {
                self.run_test(profile.clone(), password.clone(), cx)
            }
        }
    }

    pub fn save_profile(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        persist: bool,
        cx: &mut Context<Self>,
    ) {
        let id = profile.id;
        {
            let st = cx.global::<AppState>();
            // The proxy password goes to the keychain; the saved profile never holds it.
            match profile.proxy_password.take() {
                Some(pw) => st.store_proxy_secret(id, &pw),
                None if profile.transport.is_default() => st.forget_proxy_secret(id),
                None => {}
            }
            match &password {
                Some(pw) => st.store_secret(id, pw, persist),
                None if !persist => {
                    // "Save password" turned off: drop the stored one.
                    st.forget_secret(id);
                }
                None => {}
            }
        }
        match self.profiles.iter().position(|p| p.id == id) {
            Some(i) => {
                self.profiles[i] = profile;
                self.selected = Some(i);
            }
            None => {
                self.profiles.insert(0, profile);
                self.selected = Some(0);
            }
        }
        self.persist(cx);
        cx.notify();
    }

    // ---- list actions ----------------------------------------------------------------------

    pub fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self.selected_profile().cloned() else {
            return;
        };
        let mut copy = src.clone();
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (copy)", src.name);
        let secret = cx.global::<AppState>().secret_for(&src);
        self.save_profile(copy.clone(), secret, true, cx);
    }

    pub fn delete_profile(&mut self, id: Uuid, cx: &mut Context<Self>) {
        cx.global::<AppState>().forget_secret(id);
        self.profiles.retain(|p| p.id != id);
        self.selected = (!self.profiles.is_empty())
            .then(|| self.selected.unwrap_or(0).min(self.profiles.len() - 1));
        self.persist(cx);
        cx.notify();
    }

    pub fn confirm_delete_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.selected_profile().cloned() else {
            return;
        };
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            let id = p.id;
            alert
                .title(format!("Delete \"{}\"?", p.name))
                .description(
                    "The connection and its saved password will be removed. This cannot be undone.",
                )
                .ok_text("Delete")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    me.update(cx, |m, cx| m.delete_profile(id, cx));
                    true
                })
        });
    }

    // ---- connect / test --------------------------------------------------------------------

    /// Start connecting to the selected profile, prompting for a password when none is stored.
    pub fn connect_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let Some(profile) = self.selected_profile().cloned() else {
            return;
        };
        if profile.auth != saveslot_core::AuthMethod::Password {
            self.connect_with(profile, None, cx);
            return;
        }
        use saveslot_core::AuthSource as Src;
        match profile.auth_source.clone() {
            Src::AskEveryTime => self.prompt_password(profile, false, window, cx),
            Src::RememberUntilRestart => match cx.global::<AppState>().session_secret(profile.id) {
                Some(s) => self.connect_with(profile, Some(s), cx),
                None => self.prompt_password(profile, true, window, cx),
            },
            Src::Keychain => match cx.global::<AppState>().secret_for(&profile) {
                Some(s) => self.connect_with(profile, Some(s), cx),
                None => self.prompt_password(profile, true, window, cx),
            },
            Src::PgPass | Src::EnvVar { .. } | Src::Command { .. } => {
                self.connect_with_external(profile, cx)
            }
        }
    }

    /// Look the password up (a command may take seconds, so off the UI thread), then connect.
    fn connect_with_external(&mut self, profile: ConnectionProfile, cx: &mut Context<Self>) {
        self.failure = None;
        self.connecting = Some(profile.name.clone());
        cx.notify();
        let looked_up = profile.clone();
        self.resolve_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { saveslot_store::resolve_external(&looked_up) })
                .await;
            this.update(cx, |m, cx| {
                m.resolve_task = None;
                match res {
                    Ok(secret) => {
                        m.connecting = None;
                        m.connect_with(profile, Some(secret), cx);
                    }
                    Err(e) => {
                        m.connecting = None;
                        m.failure = Some(Failure {
                            title: "Could not get the password".into(),
                            hint: format!(
                                "The password source is “{}”. Check it in the connection settings.",
                                profile.auth_source.label()
                            )
                            .into(),
                            details: e.to_string().into(),
                            show_details: true,
                        });
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }

    /// Ask for the password. `remember` keeps it in memory until SaveSlot quits; without it nothing
    /// is kept beyond the connection itself.
    fn prompt_password(
        &mut self,
        profile: ConnectionProfile,
        remember: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let me = cx.entity();
        let name = profile.name.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            let profile = profile.clone();
            let input_for_ok = input.clone();
            alert
                .title(format!("Password for {name}"))
                .description(
                    v_flex()
                        .gap_2()
                        .child(Label::new(if remember {
                            "Remembered until you quit SaveSlot."
                        } else {
                            "Not remembered: you are asked at every connect."
                        }))
                        .child(Input::new(&input)),
                )
                .ok_text("Connect")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let pw = Secret::new(input_for_ok.read(cx).value().to_string());
                    // Remember for this session only; an empty password means "no password".
                    if remember {
                        cx.global::<AppState>().store_secret(profile.id, &pw, false);
                    }
                    let profile = profile.clone();
                    me.update(cx, |m, cx| m.connect_with(profile, Some(pw), cx));
                    true
                })
        });
    }

    pub fn connect_with(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) {
        // Session-level settings (time zone, statement timeout) apply to every connection opened
        // from this profile until the next connect.
        cx.global::<AppState>()
            .settings
            .user
            .apply_to_profile(&mut profile);
        cx.global::<AppState>().with_proxy_secret(&mut profile);
        self.failure = None;
        self.connecting = Some(profile.name.clone());
        let rt = cx.global::<AppState>().runtime.clone();
        self.connect_task = Some(cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let res = SessionHandle::connect(&rt, &profile, password.clone()).await;
            crate::perf::since("connect", started);
            this.update(cx, |this, cx| {
                this.connecting = None;
                this.connect_task = None;
                match res {
                    Ok(session) => {
                        let st = cx.global_mut::<AppState>();
                        st.touch_last_used(profile.id);
                        st.flush();
                        cx.emit(ManagerEvent::Opened {
                            profile,
                            password,
                            session,
                        });
                    }
                    Err(e) => this.show_failure(&e, profile.expected_flavor),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Cancel an in-progress connect: dropping the task also aborts the connect on the driver runtime.
    pub fn cancel_connect(&mut self, cx: &mut Context<Self>) {
        if self.connecting.take().is_some() {
            self.connect_task = None;
            self.resolve_task = None;
            cx.notify();
        }
    }

    fn show_failure(&mut self, e: &CoreError, flavor: Option<saveslot_core::ServerFlavor>) {
        let (title, hint, details) = describe_failure(e, flavor);
        self.failure = Some(Failure {
            title: title.into(),
            hint: hint.into(),
            details: details.into(),
            show_details: false,
        });
    }

    fn run_test(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<Secret>,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form.clone() else {
            return;
        };
        // A blank password field on an existing profile means "use the saved one".
        let password = password.or_else(|| cx.global::<AppState>().secret_for(&profile));
        cx.global::<AppState>()
            .settings
            .user
            .apply_to_profile(&mut profile);
        cx.global::<AppState>().with_proxy_secret(&mut profile);
        let rt = cx.global::<AppState>().runtime.clone();
        self.test_task = Some(cx.spawn(async move |_this, cx| {
            // Passwords that live elsewhere are looked up for the test too.
            let password = if profile.auth_source.is_external() {
                let looked_up = profile.clone();
                match cx
                    .background_spawn(async move { saveslot_store::resolve_external(&looked_up) })
                    .await
                {
                    Ok(s) => Some(s),
                    Err(e) => {
                        form.update(cx, |f, cx| {
                            f.set_test_result(
                                Err((
                                    SharedString::from(format!("Could not get the password. {e}")),
                                    SharedString::from(e.to_string()),
                                )),
                                cx,
                            )
                        });
                        return;
                    }
                }
            } else {
                password
            };
            let started = Instant::now();
            let res = SessionHandle::connect(&rt, &profile, password).await;
            let out = match res {
                Ok(s) => {
                    let msg = success_summary(s.info(), started.elapsed());
                    s.close();
                    Ok(SharedString::from(msg))
                }
                Err(e) => {
                    let (title, hint, details) = describe_failure(&e, profile.expected_flavor);
                    Err((
                        SharedString::from(format!("{title}. {hint}")),
                        SharedString::from(details),
                    ))
                }
            };
            form.update(cx, |f, cx| f.set_test_result(out, cx));
        }));
    }

    /// Design §6.1: store the task, await a `SessionHandle` call, update via `WeakEntity`.
    pub fn run_async_demo(&mut self, cx: &mut Context<Self>) {
        let session = cx.global::<AppState>().demo_session.clone();
        self.demo_status = "running…".into();
        self.demo_task = Some(cx.spawn(async move |this, cx| {
            let res = session.sleep(Duration::from_millis(500)).await;
            let status = match res {
                Ok(rs) => format!("done ({} row)", rs.rows.len()),
                Err(e) => format!("failed: {e}"),
            };
            // A closed screen simply ignores the result: `update` errs on a dead entity.
            this.update(cx, |this, cx| {
                this.demo_status = status;
                this.demo_task = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    #[cfg(test)]
    pub fn failure_details_for_test(&self) -> String {
        self.failure
            .as_ref()
            .map(|f| format!("{} {} {}", f.title, f.hint, f.details))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn failure_title(&self) -> Option<String> {
        self.failure.as_ref().map(|f| f.title.to_string())
    }
}

impl Focusable for ConnectionManager {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ConnectionManager {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = is_dark(cx);
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let selected_bg = cx.theme().accent;

        let rows: Vec<_> = self
            .profiles
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut chip = div().w(px(6.)).h_full().rounded_sm();
                if let Some(color) = env_color(p.color, dark) {
                    chip = chip.bg(color);
                }
                let is_sel = self.selected == Some(i);
                h_flex()
                    .id(("conn", i))
                    .gap_3()
                    .px_3()
                    .h(px(56.))
                    .border_b_1()
                    .border_color(border)
                    .when_selected(is_sel, selected_bg)
                    .child(chip)
                    .child(Icon::new(IconName::Database))
                    .child(
                        v_flex()
                            .child(Label::new(p.name.clone()))
                            .child(Label::new(p.summary()).text_color(muted)),
                    )
                    .child(div().flex_1())
                    .child(Label::new(env_label(p.color)).text_color(muted))
                    .children(p.read_only.then(|| Icon::new(IconName::Lock)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.selected = Some(i);
                        if ev.click_count() >= 2 {
                            this.connect_selected(window, cx);
                        }
                        cx.notify();
                    }))
                    .context_menu(|menu, _, _| {
                        menu.menu("Connect", Box::new(Connect))
                            .menu("Edit…", Box::new(EditConnection))
                            .menu("Duplicate", Box::new(DuplicateConnection))
                            .menu("Delete…", Box::new(DeleteConnection))
                    })
            })
            .collect();

        let mut list = v_flex()
            .flex_1()
            .id("conn-list")
            .overflow_y_scroll()
            .children(rows);
        if self.profiles.is_empty() {
            list = list.child(
                v_flex().p_6().gap_2().child(Label::new("No connections yet")).child(
                    Label::new("Create one with “New connection”, or paste a postgresql:// URL in the form.").text_color(muted),
                ),
            );
        }

        let mut toolbar = h_flex()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(IconName::Server))
            .child(Label::new("Connections"))
            .child(div().flex_1())
            .child(Label::new(format!("async demo: {}", self.demo_status)).text_color(muted));
        toolbar = toolbar
            .child(
                Button::new("async")
                    .small()
                    .label("Async demo")
                    .on_click(cx.listener(|this, _, _, cx| this.run_async_demo(cx))),
            )
            .child(
                Button::new("settings")
                    .ghost()
                    .label("Settings")
                    .on_click(|_, window, cx| crate::settings_view::open_settings(window, cx)),
            )
            .child(
                Button::new("new")
                    .primary()
                    .icon(IconName::Plus)
                    .label("New connection")
                    .on_click(cx.listener(|this, _, window, cx| this.new_connection(window, cx))),
            )
            .child(
                Button::new("connect")
                    .icon(IconName::Play)
                    .label("Connect")
                    .disabled(self.selected.is_none() || self.connecting.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.connect_selected(window, cx))),
            );

        let mut body = v_flex().flex_1().size_full();
        if let Some(n) = &self.load_notice {
            body = body.child(
                div()
                    .p_3()
                    .child(Label::new(n.clone()).text_color(cx.theme().danger)),
            );
        }
        if let Some(name) = &self.connecting {
            body = body.child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .child(Spinner::new())
                    .child(Label::new(format!("Connecting to {name}…")))
                    .child(
                        Button::new("cancel-connect")
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_connect(cx))),
                    ),
            );
        }
        if let Some(f) = &self.failure {
            let mut b = v_flex()
                .gap_1()
                .p_3()
                .child(Label::new(f.title.clone()).text_color(cx.theme().danger))
                .child(Label::new(f.hint.clone()))
                .child(
                    Button::new("toggle-details")
                        .small()
                        .ghost()
                        .label(if f.show_details {
                            "Hide details"
                        } else {
                            "Details"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(f) = this.failure.as_mut() {
                                f.show_details = !f.show_details;
                            }
                            cx.notify();
                        })),
                );
            if f.show_details {
                b = b.child(Label::new(f.details.clone()).text_color(muted));
            }
            body = body.child(b);
        }
        body = body.child(list);

        h_flex()
            .id("connection-manager")
            .key_context(CTX_CONNECTION_MANAGER)
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(
                cx.listener(|this, _: &NewConnection, window, cx| this.new_connection(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &EditConnection, window, cx| this.edit_selected(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DuplicateConnection, _, cx| this.duplicate_selected(cx)),
            )
            .on_action(cx.listener(|this, _: &DeleteConnection, window, cx| {
                this.confirm_delete_selected(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &Connect, window, cx| this.connect_selected(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CancelConnect, _, cx| this.cancel_connect(cx)))
            .on_action(cx.listener(|this, _: &TestConnection, _, cx| {
                if let Some(f) = this.form.clone() {
                    f.update(cx, |f, cx| f.test(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &RunAsyncDemo, _, cx| this.run_async_demo(cx)))
            .child(v_flex().flex_1().size_full().child(toolbar).child(body))
            .children(self.form.as_ref().map(|f| {
                div()
                    .w(px(420.))
                    .h_full()
                    .border_l_1()
                    .border_color(border)
                    .child(f.clone())
            }))
    }
}

trait SelectedBg: gpui_kit::Styled + Sized {
    fn when_selected(self, selected: bool, bg: gpui_kit::Hsla) -> Self {
        if selected { self.bg(bg) } else { self }
    }
}
impl<T: gpui_kit::Styled + Sized> SelectedBg for T {}
