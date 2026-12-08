//! The connection form (side panel): General, Server and TLS sections, URL paste, Save/Test.
//! Engines without network access (SQLite) show a File section instead of Server, TLS and Route;
//! which sections apply is decided by the engine's capabilities.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use saveslot_core::{Capabilities, ConnectionProfile, Secret, SqliteOpenMode, TlsMode};

use crate::form_model::{
    AUTH_SOURCES, COLOR_CHOICES, ENGINE_CHOICES, FormValues, OPEN_MODES, ROUTES, auth_source_name,
    color_from_name, color_index, engine_choice, engine_from_choice, open_mode_from_name,
    open_mode_name, port_hint, route_name,
};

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
    /// The SQLite database file.
    Database,
}

pub struct ConnectionForm {
    base: ConnectionProfile,
    is_new: bool,
    engine: Entity<SelectState<Vec<&'static str>>>,
    file_path: Entity<InputState>,
    open_mode: Entity<SelectState<Vec<&'static str>>>,
    /// Recently used database files, newest first (from `state.json`).
    recent_files: Vec<PathBuf>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    url: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    auth_source: Entity<SelectState<Vec<&'static str>>>,
    auth_detail: Entity<InputState>,
    ca: Entity<InputState>,
    statement_timeout: Entity<InputState>,
    lock_timeout: Entity<InputState>,
    idle_tx_timeout: Entity<InputState>,
    app_suffix: Entity<InputState>,
    keepalive: Entity<InputState>,
    route: Entity<SelectState<Vec<&'static str>>>,
    proxy_addr: Entity<InputState>,
    proxy_user: Entity<InputState>,
    proxy_password: Entity<InputState>,
    extra_sets: Entity<EditorState>,
    startup_script: Entity<EditorState>,
    cert: Entity<InputState>,
    key: Entity<InputState>,
    color: Entity<SelectState<Vec<&'static str>>>,
    tls: Entity<SelectState<Vec<&'static str>>>,
    save_password: bool,
    read_only: bool,
    keychain_persistent: bool,
    /// Validation or paste error shown under the form.
    pub error: Option<SharedString>,
    /// Why the pasted URL was rejected; shown under the URL box, which is at the top of a long
    /// scrolling form (the general error is at the bottom and easy to miss).
    url_error: Option<SharedString>,
    /// Outcome of the last connection test (rendered under the buttons).
    pub test_result: Option<Result<SharedString, (SharedString, SharedString)>>,
    pub testing: bool,
    /// Length of the paste box at the last change, to tell a paste from typing.
    url_len: usize,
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
        recent_files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_new = profile.is_none();
        let base = profile.unwrap_or_else(|| ConnectionProfile::new(""));
        let engine = cx.new(|cx| {
            let ix = ENGINE_CHOICES
                .iter()
                .position(|n| *n == engine_choice(base.engine))
                .unwrap_or(0);
            SelectState::new(
                ENGINE_CHOICES.to_vec(),
                Some(IndexPath::new(ix)),
                window,
                cx,
            )
        });
        let open_mode =
            cx.new(|cx| SelectState::new(OPEN_MODES.to_vec(), Some(IndexPath::new(0)), window, cx));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Password")
        });
        let route = cx.new(|cx| {
            SelectState::new(
                ROUTES.to_vec(),
                Some(IndexPath::new(
                    ROUTES
                        .iter()
                        .position(|n| *n == route_name(&base.transport))
                        .unwrap_or(0),
                )),
                window,
                cx,
            )
        });
        let proxy_password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Proxy password (blank keeps the saved one)")
        });
        let auth_source = cx.new(|cx| {
            SelectState::new(
                AUTH_SOURCES.to_vec(),
                Some(IndexPath::new(
                    AUTH_SOURCES
                        .iter()
                        .position(|n| *n == auth_source_name(&base.auth_source))
                        .unwrap_or(0),
                )),
                window,
                cx,
            )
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
            engine,
            file_path: input(window, cx, "/path/to/database.sqlite"),
            open_mode,
            recent_files,
            name: input(window, cx, "Connection name"),
            folder: input(window, cx, "Folder, e.g. Prod/EU (empty: no folder)"),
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
            route,
            proxy_addr: input(window, cx, "host:port"),
            proxy_user: input(window, cx, "user (optional)"),
            proxy_password,
            auth_source,
            auth_detail: input(window, cx, "Variable name, or command and arguments"),
            statement_timeout: input(window, cx, "seconds, empty = server default, 0 = off"),
            lock_timeout: input(window, cx, "seconds"),
            idle_tx_timeout: input(window, cx, "seconds"),
            app_suffix: input(window, cx, "shown in pg_stat_activity"),
            keepalive: input(window, cx, "ping every N seconds while idle, empty = off"),
            extra_sets: cx.new(|cx| EditorState::new(window, cx).line_number(false)),
            startup_script: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
            }),
            ca: input(window, cx, "CA certificate (PEM)"),
            cert: input(window, cx, "Client certificate (PEM)"),
            key: input(window, cx, "Client key (PEM)"),
            color,
            tls,
            save_password: true,
            read_only: base.read_only,
            keychain_persistent,
            error: None,
            url_error: None,
            test_result: None,
            testing: false,
            url_len: 0,
            _subs: Vec::new(),
        };
        this.set_values(&FormValues::from_profile(&base), window, cx);
        // Pasting into the URL box fills the form at once; typing waits for Enter, so a half-typed
        // URL is never applied.
        let sub = cx.subscribe_in(
            &this.url,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.paste_url(window, cx),
                InputEvent::Change => {
                    let len = Self::text(&this.url, cx).len();
                    let pasted = len > this.url_len + 1;
                    this.url_len = len;
                    if pasted {
                        this.paste_url_quietly(window, cx);
                    }
                }
                _ => {}
            },
        );
        this._subs.push(sub);
        this
    }

    fn text(e: &Entity<InputState>, cx: &gpui_kit::App) -> String {
        e.read(cx).value().to_string()
    }

    pub fn values(&self, cx: &gpui_kit::App) -> FormValues {
        FormValues {
            engine: engine_from_choice(
                self.engine
                    .read(cx)
                    .selected_value()
                    .copied()
                    .unwrap_or(ENGINE_CHOICES[0]),
            ),
            file_path: Self::text(&self.file_path, cx),
            open_mode: open_mode_from_name(
                self.open_mode
                    .read(cx)
                    .selected_value()
                    .copied()
                    .unwrap_or(OPEN_MODES[0]),
            ),
            name: Self::text(&self.name, cx),
            folder: Self::text(&self.folder, cx),
            host: Self::text(&self.host, cx),
            port: Self::text(&self.port, cx),
            database: Self::text(&self.database, cx),
            user: Self::text(&self.user, cx),
            password: Self::text(&self.password, cx),
            auth_source: self
                .auth_source
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(AUTH_SOURCES[0])
                .to_owned(),
            auth_detail: Self::text(&self.auth_detail, cx),
            route: self
                .route
                .read(cx)
                .selected_value()
                .copied()
                .unwrap_or(ROUTES[0])
                .to_owned(),
            proxy_addr: Self::text(&self.proxy_addr, cx),
            proxy_user: Self::text(&self.proxy_user, cx),
            proxy_password: Self::text(&self.proxy_password, cx),
            statement_timeout: Self::text(&self.statement_timeout, cx),
            lock_timeout: Self::text(&self.lock_timeout, cx),
            idle_tx_timeout: Self::text(&self.idle_tx_timeout, cx),
            app_suffix: Self::text(&self.app_suffix, cx),
            keepalive: Self::text(&self.keepalive, cx),
            extra_sets: self.extra_sets.read(cx).value().to_string(),
            startup_script: self.startup_script.read(cx).value().to_string(),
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
        let engine = engine_choice(v.engine);
        self.engine
            .update(cx, |s, cx| s.set_selected_value(&engine, window, cx));
        set(&self.file_path, &v.file_path, window, cx);
        let mode = open_mode_name(v.open_mode);
        self.open_mode
            .update(cx, |s, cx| s.set_selected_value(&mode, window, cx));
        set(&self.name, &v.name, window, cx);
        set(&self.folder, &v.folder, window, cx);
        set(&self.host, &v.host, window, cx);
        set(&self.port, &v.port, window, cx);
        set(&self.database, &v.database, window, cx);
        set(&self.user, &v.user, window, cx);
        set(&self.password, &v.password, window, cx);
        set(&self.auth_detail, &v.auth_detail, window, cx);
        set(&self.proxy_addr, &v.proxy_addr, window, cx);
        set(&self.proxy_user, &v.proxy_user, window, cx);
        set(&self.proxy_password, &v.proxy_password, window, cx);
        let route: &'static str = ROUTES
            .iter()
            .find(|n| **n == v.route)
            .copied()
            .unwrap_or(ROUTES[0]);
        self.route
            .update(cx, |s, cx| s.set_selected_value(&route, window, cx));
        set(&self.statement_timeout, &v.statement_timeout, window, cx);
        set(&self.lock_timeout, &v.lock_timeout, window, cx);
        set(&self.idle_tx_timeout, &v.idle_tx_timeout, window, cx);
        set(&self.app_suffix, &v.app_suffix, window, cx);
        set(&self.keepalive, &v.keepalive, window, cx);
        let (sets, script) = (v.extra_sets.clone(), v.startup_script.clone());
        self.extra_sets
            .update(cx, |e, cx| e.set_value(sets, window, cx));
        self.startup_script
            .update(cx, |e, cx| e.set_value(script, window, cx));
        let src: &'static str = AUTH_SOURCES
            .iter()
            .find(|n| **n == v.auth_source)
            .copied()
            .unwrap_or(AUTH_SOURCES[0]);
        self.auth_source
            .update(cx, |s, cx| s.set_selected_value(&src, window, cx));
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

    #[cfg(test)]
    pub fn url_error_for_test(&self) -> Option<&str> {
        self.url_error.as_deref()
    }

    #[cfg(test)]
    pub fn focus_url_for_test(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = url.to_owned();
        self.url.update(cx, |s, cx| {
            s.set_value(url, window, cx);
            s.focus(window, cx);
        });
    }

    /// Apply a pasted URL; one that does not parse stays in the box without an error, since the
    /// text may be something else (the user can still press Enter to see why it fails).
    fn paste_url_quietly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = Self::text(&self.url, cx);
        if self.values(cx).apply_url(&url).is_ok() {
            self.paste_url(window, cx);
        }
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
                self.url_error = None;
                self.set_values(&v, window, cx);
                self.url.update(cx, |s, cx| s.set_value("", window, cx));
            }
            Err(e) => self.url_error = Some(e.to_string().into()),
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
            PathField::Database => &self.file_path,
        };
        target.update(cx, |s, cx| s.set_value(path, window, cx));
    }

    /// "New file…": pick where to create a database; the file is created on first connect.
    fn new_database_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = PathBuf::from(Self::text(&self.file_path, cx).trim());
        let dir = current
            .parent()
            .filter(|p| p.is_dir())
            .map(PathBuf::from)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&dir, Some("database.sqlite"));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                this.update_in(cx, |this, window, cx| {
                    this.pick_file(p, SqliteOpenMode::Create, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Use `path` as the database file, opened with `mode`.
    fn pick_file(
        &mut self,
        path: PathBuf,
        mode: SqliteOpenMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = path.to_string_lossy().into_owned();
        self.file_path
            .update(cx, |s, cx| s.set_value(text, window, cx));
        let mode = open_mode_name(mode);
        self.open_mode
            .update(cx, |s, cx| s.set_selected_value(&mode, window, cx));
        cx.notify();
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
        let section = |t: &'static str| {
            Label::new(t)
                .text_size(crate::ui::text::SM)
                .font_semibold()
                .text_color(muted)
        };
        let values = self.values(cx);
        let tls_mode = values.tls_mode;
        let caps = values.engine.capabilities();

        let mut col = v_flex()
            .id("connection-form")
            // Enter in a field reaches the manager's `Connect` binding too, which would connect
            // the profile selected in the list instead of the one being edited. Swallow it here.
            .on_action(|_: &crate::actions::Connect, _, _| {})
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
                .text_size(crate::ui::text::XL)
                .font_semibold(),
            )
            .child(field("Database type", Select::new(&self.engine), cx));
        if caps.contains(Capabilities::NETWORK) {
            col = col.child(field(
                "Paste URL (Enter to apply)",
                v_flex().gap_1().child(Input::new(&self.url)).children(
                    self.url_error
                        .as_ref()
                        .map(|e| Label::new(e.clone()).text_color(cx.theme().danger)),
                ),
                cx,
            ));
        }
        col = col
            .child(section("GENERAL"))
            .child(field("Name", Input::new(&self.name), cx))
            .child(field("Folder", Input::new(&self.folder), cx))
            .child(field("Environment colour", Select::new(&self.color), cx))
            .child(
                Switch::new("read-only")
                    .label("Read-only (blocks writes)")
                    .checked(self.read_only)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.read_only = *v;
                        cx.notify();
                    })),
            );
        if caps.contains(Capabilities::LOCAL_FILE) {
            col =
                col.child(section("FILE")).child(field(
                    "Database file",
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.file_path)))
                        .child(Button::new("browse-db").label("Browse…").small().on_click(
                            cx.listener(|this, _, window, cx| {
                                this.browse(PathField::Database, window, cx)
                            }),
                        ))
                        .child(Button::new("new-db").label("New file…").small().on_click(
                            cx.listener(|this, _, window, cx| this.new_database_file(window, cx)),
                        )),
                    cx,
                ));
            col = col.child(field("Open", Select::new(&self.open_mode), cx));
            if !self.recent_files.is_empty() {
                let recent = self.recent_files.iter().enumerate().map(|(i, p)| {
                    let path = p.clone();
                    Button::new(("recent-db", i))
                        .ghost()
                        .xsmall()
                        .label(p.to_string_lossy().into_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_file(path.clone(), SqliteOpenMode::ReadWrite, window, cx)
                        }))
                });
                col = col.child(field(
                    "Recent files",
                    v_flex().items_start().children(recent),
                    cx,
                ));
            }
            col = col.child(section("SESSION")).child(field(
                "Startup script (runs once per new session; a failure fails the connection)",
                div()
                    .h(px(110.))
                    .child(Editor::new(&self.startup_script).h(gpui_kit::relative(1.))),
                cx,
            ));
            return self.render_footer(col, cx);
        }
        col = col
            .child(section("SERVER"))
            .child(field("Host", Input::new(&self.host), cx))
            .child(field("Port", Input::new(&self.port), cx))
            .child(Label::new(port_hint()).text_size(px(11.)).text_color(muted))
            .child(field("Database", Input::new(&self.database), cx))
            .child(field("User", Input::new(&self.user), cx))
            .child(field("Password from", Select::new(&self.auth_source), cx));
        let source = self
            .auth_source
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(AUTH_SOURCES[0]);
        if source == AUTH_SOURCES[0] {
            col = col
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
        } else if source == AUTH_SOURCES[4] || source == AUTH_SOURCES[5] {
            col = col
                .child(field(
                    if source == AUTH_SOURCES[4] {
                        "Variable"
                    } else {
                        "Command"
                    },
                    Input::new(&self.auth_detail),
                    cx,
                ))
                .child(
                    Label::new(if source == AUTH_SOURCES[4] {
                        "Read when you connect."
                    } else {
                        "Run without a shell when you connect (10 s limit). Its output is used as the password and never saved or logged."
                    })
                    .text_size(px(11.))
                    .text_color(muted),
                );
        }
        if source == AUTH_SOURCES[0] && !self.keychain_persistent {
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
        col = col.child(section("ROUTE"));
        col = col.child(field("Connect", Select::new(&self.route), cx));
        let routed = self.route.read(cx).selected_value().copied() != Some(ROUTES[0]);
        if routed {
            col = col
                .child(field("Proxy address", Input::new(&self.proxy_addr), cx))
                .child(field("Proxy user", Input::new(&self.proxy_user), cx))
                .child(field(
                    "Proxy password",
                    Input::new(&self.proxy_password),
                    cx,
                ));
        }
        col = col
            .child(section("SESSION"))
            .child(field(
                "Statement timeout (s)",
                Input::new(&self.statement_timeout),
                cx,
            ))
            .child(field(
                "Lock timeout (s)",
                Input::new(&self.lock_timeout),
                cx,
            ))
            .child(field(
                "Idle-in-transaction timeout (s)",
                Input::new(&self.idle_tx_timeout),
                cx,
            ))
            .child(field(
                "Application name suffix",
                Input::new(&self.app_suffix),
                cx,
            ))
            .child(field("Keep-alive (s)", Input::new(&self.keepalive), cx))
            .child(field(
                "Extra settings (name = value, one per line)",
                div()
                    .h(px(70.))
                    .child(Editor::new(&self.extra_sets).h(gpui_kit::relative(1.))),
                cx,
            ))
            .child(field(
                "Startup script (runs once per new session; a failure fails the connection)",
                div()
                    .h(px(110.))
                    .child(Editor::new(&self.startup_script).h(gpui_kit::relative(1.))),
                cx,
            ));
        self.render_footer(col, cx)
    }
}

impl ConnectionForm {
    /// Error, test result and the Save / Test / Cancel buttons.
    fn render_footer(
        &self,
        mut col: gpui_kit::Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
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
                            .text_size(crate::ui::text::XS)
                            .text_color(muted),
                    );
            }
            None => {}
        }
        // Secondary actions on the left, the primary one last on the right (ADR-032).
        col.child(
            h_flex()
                .gap_2()
                .pt(crate::ui::space::SM)
                .child(
                    Button::new("cancel")
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                )
                .child(crate::ui::spacer())
                .child(
                    Button::new("test")
                        .outline()
                        .icon(IconName::PlugZap)
                        .loading(self.testing)
                        .label(if self.testing {
                            "Testing…"
                        } else {
                            "Test connection"
                        })
                        .disabled(self.testing)
                        .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                )
                .child(
                    Button::new("save")
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                ),
        )
    }
}
