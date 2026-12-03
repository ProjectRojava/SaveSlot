//! The connection form (side panel): General, Server and TLS sections, URL paste, Save/Test.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, IndexPath, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use saveslot_core::{ConnectionProfile, Secret, TlsMode};

use crate::form_model::{COLOR_CHOICES, FormValues, color_from_name, color_index, port_hint};

/// What the form asks its owner to do.
pub enum FormEvent {
    Save {
        profile: ConnectionProfile,
        password: Option<Secret>,
        save_password: bool,
    },
    Test {
        profile: ConnectionProfile,
        password: Option<Secret>,
    },
    Cancel,
}

#[derive(Clone, Copy)]
enum PathField {
    Ca,
    Cert,
    Key,
}

pub struct ConnectionForm {
    base: ConnectionProfile,
    is_new: bool,
    name: Entity<InputState>,
    url: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    ca: Entity<InputState>,
    cert: Entity<InputState>,
    key: Entity<InputState>,
    color: Entity<SelectState<Vec<&'static str>>>,
    tls: Entity<SelectState<Vec<&'static str>>>,
    save_password: bool,
    read_only: bool,
    keychain_persistent: bool,
    /// Validation or paste error shown under the form.
    pub error: Option<SharedString>,
    /// Outcome of the last connection test (rendered under the buttons).
    pub test_result: Option<Result<SharedString, (SharedString, SharedString)>>,
    pub testing: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for ConnectionForm {}

fn input(
    window: &mut Window,
    cx: &mut Context<ConnectionForm>,
    placeholder: &str,
) -> Entity<InputState> {
    let ph = placeholder.to_owned();
    cx.new(|cx| InputState::new(window, cx).placeholder(ph))
}

impl ConnectionForm {
    pub fn new(
        profile: Option<ConnectionProfile>,
        keychain_persistent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_new = profile.is_none();
        let base = profile.unwrap_or_else(|| ConnectionProfile::new(""));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let color = cx.new(|cx| {
            SelectState::new(
                COLOR_CHOICES.to_vec(),
                Some(IndexPath::new(color_index(base.color))),
                window,
                cx,
            )
        });
        let tls_names: Vec<&'static str> = TlsMode::ALL.iter().map(|m| m.as_str()).collect();
        let tls_ix = TlsMode::ALL
            .iter()
            .position(|m| *m == base.tls.mode)
            .unwrap_or(1);
        let tls =
            cx.new(|cx| SelectState::new(tls_names, Some(IndexPath::new(tls_ix)), window, cx));
        let mut this = Self {
            base: base.clone(),
            is_new,
            name: input(window, cx, "Connection name"),
            url: input(
                window,
                cx,
                "Paste postgresql://user:pass@host:5432/db?sslmode=…",
            ),
            host: input(window, cx, "localhost"),
            port: input(window, cx, "5432"),
            database: input(window, cx, "postgres"),
            user: input(window, cx, "postgres"),
            password,
            ca: input(window, cx, "CA certificate (PEM)"),
            cert: input(window, cx, "Client certificate (PEM)"),
            key: input(window, cx, "Client key (PEM)"),
            color,
            tls,
            save_password: true,
            read_only: base.read_only,
            keychain_persistent,
            error: None,
            test_result: None,
            testing: false,
            _subs: Vec::new(),
        };
        this.set_values(&FormValues::from_profile(&base), window, cx);
        // Pressing Enter in the URL box applies the URL.
        let sub = cx.subscribe_in(&this.url, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.paste_url(window, cx);
            }
        });
        this._subs.push(sub);
        this
    }

    fn text(e: &Entity<InputState>, cx: &gpui_kit::App) -> String {
        e.read(cx).value().to_string()
    }

    pub fn values(&self, cx: &gpui_kit::App) -> FormValues {
        FormValues {
            name: Self::text(&self.name, cx),
            host: Self::text(&self.host, cx),
            port: Self::text(&self.port, cx),
            database: Self::text(&self.database, cx),
            user: Self::text(&self.user, cx),
            password: Self::text(&self.password, cx),
            save_password: self.save_password,
            read_only: self.read_only,
            color: color_from_name(
                self.color
                    .read(cx)
                    .selected_value()
                    .copied()
                    .unwrap_or("none"),
            ),
            tls_mode: self
                .tls
                .read(cx)
                .selected_value()
                .and_then(|n| TlsMode::parse(n))
                .unwrap_or_default(),
            ca_path: Self::text(&self.ca, cx),
            client_cert: Self::text(&self.cert, cx),
            client_key: Self::text(&self.key, cx),
        }
    }

    pub fn set_values(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        let set = |e: &Entity<InputState>, t: &str, window: &mut Window, cx: &mut Context<Self>| {
            let t = t.to_owned();
            e.update(cx, |s, cx| s.set_value(t, window, cx));
        };
        set(&self.name, &v.name, window, cx);
        set(&self.host, &v.host, window, cx);
        set(&self.port, &v.port, window, cx);
        set(&self.database, &v.database, window, cx);
        set(&self.user, &v.user, window, cx);
        set(&self.password, &v.password, window, cx);
        set(&self.ca, &v.ca_path, window, cx);
        set(&self.cert, &v.client_cert, window, cx);
        set(&self.key, &v.client_key, window, cx);
        self.save_password = v.save_password;
        self.read_only = v.read_only;
        let color = COLOR_CHOICES[color_index(v.color)];
        self.color
            .update(cx, |s, cx| s.set_selected_value(&color, window, cx));
        let mode = v.tls_mode.as_str();
        self.tls
            .update(cx, |s, cx| s.set_selected_value(&mode, window, cx));
        cx.notify();
    }

    /// Put `url` in the paste box and apply it (what typing + Enter does).
    #[cfg(test)]
    pub fn paste(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = url.to_owned();
        self.url.update(cx, |s, cx| s.set_value(url, window, cx));
        self.paste_url(window, cx);
    }

    fn paste_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = Self::text(&self.url, cx);
        if url.trim().is_empty() {
            return;
        }
        let mut v = self.values(cx);
        match v.apply_url(&url) {
            Ok(()) => {
                self.error = None;
                self.set_values(&v, window, cx);
                self.url.update(cx, |s, cx| s.set_value("", window, cx));
            }
            Err(e) => self.error = Some(e.to_string().into()),
        }
        cx.notify();
    }

    /// Validate and build the profile + password from the current fields.
    fn build(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(ConnectionProfile, Option<Secret>, bool)> {
        let v = self.values(cx);
        match v.to_profile(&self.base) {
            Ok(p) => {
                self.error = None;
                let pw = (!v.password.is_empty()).then(|| Secret::new(v.password.clone()));
                Some((p, pw, v.save_password))
            }
            Err(e) => {
                self.error = Some(e.to_string().into());
                cx.notify();
                None
            }
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some((profile, password, save_password)) = self.build(cx) {
            cx.emit(FormEvent::Save {
                profile,
                password,
                save_password,
            });
        }
    }

    pub fn test(&mut self, cx: &mut Context<Self>) {
        if let Some((profile, password, _)) = self.build(cx) {
            self.testing = true;
            self.test_result = None;
            cx.emit(FormEvent::Test { profile, password });
            cx.notify();
        }
    }

    pub fn set_test_result(
        &mut self,
        r: Result<SharedString, (SharedString, SharedString)>,
        cx: &mut Context<Self>,
    ) {
        self.testing = false;
        self.test_result = Some(r);
        cx.notify();
    }

    fn browse(&mut self, field: PathField, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select file".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.first()
            {
                let path = p.to_string_lossy().into_owned();
                this.update_in(cx, |this, window, cx| {
                    this.apply_picked(field, path, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    fn apply_picked(
        &mut self,
        field: PathField,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match field {
            PathField::Ca => &self.ca,
            PathField::Cert => &self.cert,
            PathField::Key => &self.key,
        };
        target.update(cx, |s, cx| s.set_value(path, window, cx));
    }
}

fn field(label: &'static str, body: impl IntoElement, cx: &gpui_kit::App) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            Label::new(label)
                .text_color(cx.theme().muted_foreground)
                .text_size(px(12.)),
        )
        .child(body)
}

impl ConnectionForm {
    fn file_row(
        &self,
        id: &'static str,
        label: &'static str,
        state: &Entity<InputState>,
        which: PathField,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        field(
            label,
            h_flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(state)))
                .child(Button::new(id).label("Browse…").small().on_click(
                    cx.listener(move |this, _, window, cx| this.browse(which, window, cx)),
                )),
            cx,
        )
    }
}

impl Render for ConnectionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let section = |t: &'static str| Label::new(t).text_size(px(13.)).text_color(muted);
        let tls_mode = self.values(cx).tls_mode;

        let mut col = v_flex()
            .id("connection-form")
            .overflow_y_scroll()
            .size_full()
            .gap_3()
            .p_4()
            .child(
                Label::new(if self.is_new {
                    "New connection"
                } else {
                    "Edit connection"
                })
                .text_size(px(16.)),
            )
            .child(field(
                "Paste URL (Enter to apply)",
                Input::new(&self.url),
                cx,
            ))
            .child(section("GENERAL"))
            .child(field("Name", Input::new(&self.name), cx))
            .child(field("Environment colour", Select::new(&self.color), cx))
            .child(
                Switch::new("read-only")
                    .label("Read-only (blocks writes)")
                    .checked(self.read_only)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.read_only = *v;
                        cx.notify();
                    })),
            )
            .child(section("SERVER"))
            .child(field("Host", Input::new(&self.host), cx))
            .child(field("Port", Input::new(&self.port), cx))
            .child(Label::new(port_hint()).text_size(px(11.)).text_color(muted))
            .child(field("Database", Input::new(&self.database), cx))
            .child(field("User", Input::new(&self.user), cx))
            .child(field("Password", Input::new(&self.password), cx))
            .child(
                Checkbox::new("save-password")
                    .label("Save password in the keychain")
                    .checked(self.save_password)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.save_password = *v;
                        cx.notify();
                    })),
            );
        if !self.keychain_persistent {
            col = col.child(
                Label::new("No system keychain found: passwords will not be saved.")
                    .text_color(danger),
            );
        }
        col = col
            .child(section("TLS"))
            .child(field("Mode", Select::new(&self.tls), cx));
        if tls_mode == TlsMode::Require || tls_mode == TlsMode::Prefer {
            col = col.child(
                Label::new("This mode encrypts but does not verify the server. Use verify-full for production.")
                    .text_size(px(11.))
                    .text_color(danger),
            );
        }
        col = col
            .child(self.file_row("browse-ca", "CA file", &self.ca.clone(), PathField::Ca, cx))
            .child(self.file_row(
                "browse-cert",
                "Client certificate",
                &self.cert.clone(),
                PathField::Cert,
                cx,
            ))
            .child(self.file_row(
                "browse-key",
                "Client key",
                &self.key.clone(),
                PathField::Key,
                cx,
            ));
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        match &self.test_result {
            Some(Ok(msg)) => {
                col = col.child(Label::new(msg.clone()).text_color(cx.theme().success))
            }
            Some(Err((title, details))) => {
                col = col
                    .child(Label::new(title.clone()).text_color(danger))
                    .child(
                        Label::new(details.clone())
                            .text_size(px(11.))
                            .text_color(muted),
                    );
            }
            None => {}
        }
        col.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("save")
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
                .child(
                    Button::new("test")
                        .icon(IconName::Play)
                        .label(if self.testing {
                            "Testing…"
                        } else {
                            "Test connection"
                        })
                        .disabled(self.testing)
                        .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                )
                .child(
                    Button::new("cancel")
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                ),
        )
    }
}
