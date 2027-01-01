//! The connection form, shown in a dialog over the connection list: a type picker (server or
//! SQLite file), a URL paste box, then tabs — Connection, Security, Proxy and Session for servers,
//! Connection and Session for files — and a footer with the test result and Save / Test / Cancel.
//! Which tabs apply is decided by the engine's capabilities. The form only edits values; its owner
//! saves, tests and closes it (see [`FormEvent`]).

mod folder_suggest;

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::list::ListState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, EventEmitter, HighlightStyle, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Window,
    div, px, rems,
};
use saveslot_core::{
    ConnectionProfile, EngineKind, EnvTag, Secret, TlsMode, UrlPart, UrlSegment, url_segments,
};

use crate::engine_icon::EngineIcon;
use crate::form_model::{
    AUTH_SOURCES, DdlForm, ENV_CHOICES, FileMode, FormLayout, FormValues, MY_CNF_SOURCE,
    OPEN_MODES, ROUTES, auth_source_name, ddl_dialects, open_mode_from_name, open_mode_name,
    port_after_engine_change, recent_files_for, route_name, schema_after_dialect_change,
};
use crate::i18n::t;
use crate::theme::env_color;
use crate::ui;

/// What the form asks its owner to do.
pub enum FormEvent {
    Save {
        profile: ConnectionProfile,
        password: Option<Secret>,
        save_password: bool,
        in_workspace: bool,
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
    /// The database file.
    Database,
    /// The folder of a DDL data source.
    DdlFolder,
}

/// The form's tabs. Security and Proxy exist only for engines with network access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormTab {
    Connection,
    Security,
    Proxy,
    Session,
}

/// What the shown password looks like in the pasted URL: never the password, nor its length.
const MASKED_PASSWORD: &str = "••••••";

/// The last URL applied from the paste box, kept on screen coloured by part.
struct Pasted {
    /// The URL's parts, the password already masked.
    segments: Vec<UrlSegment>,
    /// The form as the URL left it: a field keeps its colour while it still holds this value.
    values: FormValues,
}

/// The colour of each field the pasted URL filled, while it still holds what the URL put there.
#[derive(Default, Clone, Copy)]
struct Tints {
    host: Option<Hsla>,
    port: Option<Hsla>,
    database: Option<Hsla>,
    user: Option<Hsla>,
    password: Option<Hsla>,
    tls: Option<Hsla>,
}

/// The colour a part of the pasted URL is shown in, and the field it filled is marked with.
/// Scheme, punctuation and other parameters stay muted: no field shows them.
fn part_color(part: UrlPart, cx: &gpui_kit::App) -> Option<Hsla> {
    let t = cx.theme();
    match part {
        UrlPart::User => Some(t.chart_1),
        UrlPart::Password => Some(t.chart_2),
        UrlPart::Host => Some(t.chart_3),
        UrlPart::Port => Some(t.chart_4),
        UrlPart::Database => Some(t.chart_5),
        UrlPart::Tls => Some(t.info),
        UrlPart::Scheme | UrlPart::Option | UrlPart::Punctuation => None,
    }
}

/// Height of the tab body. Fixed, so the dialog does not jump when switching tabs; a longer tab
/// scrolls inside it.
const BODY_HEIGHT: f32 = 430.;

pub struct ConnectionForm {
    /// Save in the open workspace rather than on this computer; `None` without one.
    in_workspace: Option<bool>,
    choose_save_in: bool,
    base: ConnectionProfile,
    is_new: bool,
    engine: EngineKind,
    /// The type is DDL folder. `engine` keeps the type chosen before it.
    ddl_chosen: bool,
    ddl_path: Entity<InputState>,
    /// A DDL folder's dialect, shown by `dialect_select`.
    dialect: EngineKind,
    dialect_select: Entity<SelectState<Vec<&'static str>>>,
    ddl_schema: Entity<InputState>,
    read_first: Entity<EditorState>,
    tab: FormTab,
    file_path: Entity<InputState>,
    /// MySQL and MariaDB: a socket file instead of host and port.
    socket: Entity<InputState>,
    open_mode: Entity<SelectState<Vec<&'static str>>>,
    /// Recently used database files, newest first (from `state.json`).
    recent_files: Vec<PathBuf>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    /// Existing folders offered under the folder field.
    folder_suggest: Entity<ListState<folder_suggest::FolderSuggest>>,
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
    color: EnvTag,
    tls: Entity<SelectState<Vec<&'static str>>>,
    save_password: bool,
    passwordless: bool,
    read_only: bool,
    keychain_persistent: bool,
    /// The values the form opened with: anything else is an unsaved change.
    initial: FormValues,
    /// Validation error, shown in the footer so it is visible from every tab.
    pub error: Option<SharedString>,
    /// Why the pasted URL was rejected; shown under the URL box.
    url_error: Option<SharedString>,
    /// Outcome of the last connection test (rendered in the footer).
    pub test_result: Option<Result<SharedString, (SharedString, SharedString)>>,
    pub testing: bool,
    /// Length of the paste box at the last change, to tell a paste from typing.
    url_len: usize,
    pasted: Option<Pasted>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for ConnectionForm {}

fn input(
    window: &mut Window,
    cx: &mut Context<ConnectionForm>,
    placeholder: String,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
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
        Self::build_form(
            base,
            is_new,
            None,
            keychain_persistent,
            recent_files,
            window,
            cx,
        )
    }

    /// A new connection prefilled from `source` (and its saved password): a fresh id and the name
    /// "<name> (copy)", everything else as it was.
    pub fn new_copy(
        source: ConnectionProfile,
        password: Option<Secret>,
        keychain_persistent: bool,
        recent_files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut base = source;
        base.id = uuid::Uuid::new_v4();
        base.name = format!("{} (copy)", base.name);
        // A copy of a DDL folder is a new data source, whose database is named when it is saved.
        if base.ddl.is_some() {
            base.database.clear();
        }
        Self::build_form(
            base,
            true,
            password,
            keychain_persistent,
            recent_files,
            window,
            cx,
        )
    }

    /// A folder is open. `existing` is where the connection being edited lives; a new one (or a
    /// copy) may be saved in either place.
    pub fn offer_workspace(&mut self, existing: Option<bool>, cx: &mut Context<Self>) {
        self.in_workspace = Some(existing.unwrap_or(false));
        self.choose_save_in = existing.is_none();
        cx.notify();
    }

    /// Where Save puts the connection; `None` without an open folder.
    pub fn in_workspace(&self) -> Option<bool> {
        self.in_workspace
    }

    pub fn set_in_workspace(&mut self, shared: bool, cx: &mut Context<Self>) {
        self.in_workspace = Some(shared);
        cx.notify();
    }

    fn save_in_choice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let chosen = self.in_workspace.filter(|_| self.choose_save_in)?;
        let chips = [
            (false, t!("connections-form-save-in-computer")),
            (true, t!("connections-form-save-in-workspace")),
        ]
        .map(|(shared, label)| {
            Button::new(("save-in", usize::from(shared)))
                .small()
                .outline()
                .selected(chosen == shared)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_in_workspace(shared, cx)))
        });
        Some(
            h_flex()
                .gap(ui::space::SM)
                .child(ui::caption(t!("connections-form-save-in"), cx))
                .children(chips),
        )
    }

    /// The folders that exist, offered by the folder field.
    pub fn set_folders(&mut self, paths: BTreeSet<String>, cx: &mut Context<Self>) {
        self.folder_suggest
            .update(cx, |l, _| l.delegate_mut().set_paths(paths));
        cx.notify();
    }

    /// Start a new connection inside `path`. It is where the form starts, not an unsaved edit.
    pub fn preset_folder(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.initial.folder = path.clone();
        self.folder
            .update(cx, |i, cx| i.set_value(path, window, cx));
    }

    /// The folder field: suggestions while typing (Down lists them all) and, when folders
    /// exist, a menu of them for the mouse.
    fn folder_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let paths: Vec<String> = self
            .folder_suggest
            .read(cx)
            .delegate()
            .paths()
            .iter()
            .cloned()
            .collect();
        let mut field = Input::new(&self.folder).list(&self.folder_suggest);
        if !paths.is_empty() {
            let folder = self.folder.clone();
            field = field.suffix(
                Button::new("choose-folder")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronDown)
                    .tooltip(t!("connections-form-choose-folder"))
                    .dropdown_menu(move |mut menu, _, _| {
                        for p in &paths {
                            let (folder, path) = (folder.clone(), p.clone());
                            menu = menu.item(PopupMenuItem::new(p.clone()).on_click(
                                move |_, window, cx| {
                                    folder
                                        .update(cx, |i, cx| i.set_value(path.clone(), window, cx));
                                },
                            ));
                        }
                        menu
                    }),
            );
        }
        field.into_any_element()
    }

    #[cfg(test)]
    pub fn folder_suggestions_for_test(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<String> {
        use gpui_kit::component::list::ListDelegate as _;
        self.folder_suggest.update(cx, |l, cx| {
            l.delegate_mut().perform_search(query, window, cx).detach();
            l.delegate().items_for_test().to_vec()
        })
    }

    /// Pick suggestion `ix` for `query` as Down and Enter would.
    #[cfg(test)]
    pub fn pick_folder_for_test(
        &mut self,
        query: &str,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::list::ListDelegate as _;
        self.folder_suggest.update(cx, |l, cx| {
            let d = l.delegate_mut();
            d.perform_search(query, window, cx).detach();
            d.set_selected_index(Some(IndexPath::new(ix)), window, cx);
            d.confirm(false, window, cx);
        });
    }

    #[cfg(test)]
    pub fn folder_for_test(&self, cx: &gpui_kit::App) -> String {
        self.folder.read(cx).value().to_string()
    }

    fn build_form(
        base: ConnectionProfile,
        is_new: bool,
        password_value: Option<Secret>,
        keychain_persistent: bool,
        recent_files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if is_new {
                    t!("connections-form-password-placeholder")
                } else {
                    t!("connections-form-password-keep")
                })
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
                .placeholder(t!("connections-form-proxy-password-placeholder"))
        });
        let layout = FormLayout::for_capabilities(base.engine.capabilities());
        let open_mode = cx.new(|cx| {
            SelectState::new(
                layout.open_modes.clone(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let auth_source = cx.new(|cx| {
            SelectState::new(
                layout.auth_sources.clone(),
                Some(IndexPath::new(
                    layout
                        .auth_sources
                        .iter()
                        .position(|n| *n == auth_source_name(&base.auth_source))
                        .unwrap_or(0),
                )),
                window,
                cx,
            )
        });
        let dialect = EngineKind::Postgres;
        let dialect_select = cx.new(|cx| {
            let dialects: Vec<EngineKind> = ddl_dialects().collect();
            let names: Vec<_> = dialects.iter().map(|e| e.display_name()).collect();
            let ix = dialects.iter().position(|e| *e == dialect);
            SelectState::new(names, ix.map(IndexPath::new), window, cx)
        });
        let tls_names: Vec<&'static str> = layout.tls_modes.iter().map(|m| m.as_str()).collect();
        let tls_ix = layout
            .tls_modes
            .iter()
            .position(|m| *m == base.tls.mode)
            .unwrap_or(1);
        let tls =
            cx.new(|cx| SelectState::new(tls_names, Some(IndexPath::new(tls_ix)), window, cx));
        let folder = input(window, cx, t!("connections-form-folder-placeholder"));
        let mut this = Self {
            in_workspace: None,
            choose_save_in: false,
            base: base.clone(),
            is_new,
            engine: FormValues::from_profile(&base).engine,
            ddl_chosen: false,
            ddl_path: input(window, cx, t!("connections-form-ddl-path-placeholder")),
            dialect,
            dialect_select,
            ddl_schema: input(window, cx, String::new()),
            read_first: cx.new(|cx| EditorState::new(window, cx).line_number(false)),
            tab: FormTab::Connection,
            file_path: input(window, cx, file_placeholder(base.engine)),
            socket: input(window, cx, t!("connections-form-socket-placeholder")),
            open_mode,
            recent_files,
            name: input(window, cx, t!("connections-form-name-placeholder")),
            folder: folder.clone(),
            folder_suggest: cx
                .new(|cx| ListState::new(folder_suggest::FolderSuggest::new(folder), window, cx)),
            url: input(window, cx, t!("connections-form-url-placeholder")),
            host: input(window, cx, "localhost".into()),
            port: input(window, cx, "5432".into()),
            database: input(window, cx, "postgres".into()),
            user: input(window, cx, "postgres".into()),
            password,
            route,
            proxy_addr: input(window, cx, "host:port".into()),
            proxy_user: input(window, cx, t!("connections-form-optional")),
            proxy_password,
            auth_source,
            auth_detail: input(window, cx, String::new()),
            statement_timeout: input(window, cx, t!("connections-form-server-default")),
            lock_timeout: input(window, cx, t!("connections-form-server-default")),
            idle_tx_timeout: input(window, cx, t!("connections-form-server-default")),
            app_suffix: input(window, cx, t!("connections-form-app-suffix-placeholder")),
            keepalive: input(window, cx, t!("connections-form-off")),
            extra_sets: cx.new(|cx| EditorState::new(window, cx).line_number(false)),
            startup_script: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
            }),
            ca: input(window, cx, t!("connections-form-ca-placeholder")),
            cert: input(window, cx, t!("connections-form-cert-placeholder")),
            key: input(window, cx, t!("connections-form-key-placeholder")),
            color: base.color,
            tls,
            save_password: true,
            passwordless: false,
            read_only: base.read_only,
            keychain_persistent,
            initial: FormValues::from_profile(&base),
            error: None,
            url_error: None,
            test_result: None,
            testing: false,
            url_len: 0,
            pasted: None,
            _subs: Vec::new(),
        };
        // What DDL folder starts with when it is chosen.
        let schema = schema_after_dialect_change(dialect, dialect, "");
        this.ddl_schema
            .update(cx, |i, cx| i.set_value(schema, window, cx));
        let mut values = FormValues::from_profile(&base);
        if let Some(pw) = password_value {
            values.password = pw.expose().to_owned();
        }
        this.set_values(&values, window, cx);
        // What the fields read back, not what was put in, so nothing counts as changed at first.
        this.initial = this.values(cx);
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
                    } else if this.url_error.take().is_some() {
                        // The user is fixing the URL: the old reason no longer applies.
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        this._subs.push(sub);
        let sub = cx.subscribe_in(
            &this.dialect_select,
            window,
            |this, _, ev: &SelectEvent<Vec<&'static str>>, window, cx| {
                if let SelectEvent::Confirm(Some(name)) = ev
                    && let Some(to) = EngineKind::from_display_name(name)
                {
                    this.change_dialect(to, window, cx);
                }
            },
        );
        this._subs.push(sub);
        this
    }

    fn change_dialect(&mut self, to: EngineKind, window: &mut Window, cx: &mut Context<Self>) {
        let schema = Self::text(&self.ddl_schema, cx);
        let schema = schema_after_dialect_change(self.dialect, to, &schema);
        self.ddl_schema
            .update(cx, |i, cx| i.set_value(schema, window, cx));
        self.dialect = to;
        cx.notify();
    }

    /// The DDL folder segment of the type switch.
    pub fn choose_ddl_folder(&mut self, cx: &mut Context<Self>) {
        self.ddl_chosen = true;
        self.tab = FormTab::Connection;
        cx.notify();
    }

    fn text(e: &Entity<InputState>, cx: &gpui_kit::App) -> String {
        e.read(cx).value().to_string()
    }

    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// Whether any field differs from what the form opened with.
    pub fn is_dirty(&self, cx: &gpui_kit::App) -> bool {
        self.values(cx) != self.initial
    }

    pub fn values(&self, cx: &gpui_kit::App) -> FormValues {
        FormValues {
            ddl: self.ddl_chosen.then(|| DdlForm {
                path: Self::text(&self.ddl_path, cx),
                dialect: self.dialect,
                schema: Self::text(&self.ddl_schema, cx),
                read_first: self.read_first.read(cx).value().to_string(),
            }),
            socket: Self::text(&self.socket, cx),
            engine: self.engine,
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
            auth_source: self.auth_source_name(cx).to_owned(),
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
            passwordless: self.passwordless,
            read_only: self.read_only,
            color: self.color,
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

    fn auth_source_name(&self, cx: &gpui_kit::App) -> &'static str {
        self.auth_source
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(AUTH_SOURCES[0])
    }

    pub fn set_values(&mut self, v: &FormValues, window: &mut Window, cx: &mut Context<Self>) {
        let set = |e: &Entity<InputState>, t: &str, window: &mut Window, cx: &mut Context<Self>| {
            let t = t.to_owned();
            e.update(cx, |s, cx| s.set_value(t, window, cx));
        };
        self.set_engine(v.engine, window, cx);
        // Without a folder in `v`, what was typed for one stays.
        if let Some(ddl) = &v.ddl {
            self.choose_ddl_folder(cx);
            self.dialect = ddl.dialect;
            let name = ddl.dialect.display_name();
            self.dialect_select
                .update(cx, |s, cx| s.set_selected_value(&name, window, cx));
            set(&self.ddl_path, &ddl.path, window, cx);
            set(&self.ddl_schema, &ddl.schema, window, cx);
            let read_first = ddl.read_first.clone();
            self.read_first
                .update(cx, |e, cx| e.set_value(read_first, window, cx));
        }
        set(&self.file_path, &v.file_path, window, cx);
        set(&self.socket, &v.socket, window, cx);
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
        let src: &'static str = FormLayout::for_capabilities(self.engine.capabilities())
            .auth_sources
            .into_iter()
            .find(|n| *n == v.auth_source)
            .unwrap_or(AUTH_SOURCES[0]);
        self.auth_source
            .update(cx, |s, cx| s.set_selected_value(&src, window, cx));
        set(&self.ca, &v.ca_path, window, cx);
        set(&self.cert, &v.client_cert, window, cx);
        set(&self.key, &v.client_key, window, cx);
        self.save_password = v.save_password;
        self.passwordless = v.passwordless;
        self.read_only = v.read_only;
        self.color = v.color;
        let mode = v.tls_mode.as_str();
        self.tls
            .update(cx, |s, cx| s.set_selected_value(&mode, window, cx));
        cx.notify();
    }

    /// Switch between a server, a MySQL or MariaDB server, and a file connection. A tab the new
    /// kind does not have falls back to Connection, a default port follows the engine, and the
    /// lists of password sources and TLS modes become the new engine's.
    fn set_engine(&mut self, engine: EngineKind, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.engine;
        self.engine = engine;
        self.ddl_chosen = false;
        let layout = self.layout();
        let port = port_after_engine_change(from, engine, &Self::text(&self.port, cx));
        self.port.update(cx, |s, cx| s.set_value(port, window, cx));
        let source = self.auth_source_name(cx);
        let keep = layout.auth_sources.iter().position(|n| *n == source);
        self.auth_source.update(cx, |s, cx| {
            s.set_items(layout.auth_sources.clone(), window, cx);
            s.set_selected_index(Some(IndexPath::new(keep.unwrap_or(0))), window, cx);
        });
        let mode = self.open_mode.read(cx).selected_value().copied();
        let keep = layout.open_modes.iter().position(|n| Some(*n) == mode);
        self.open_mode.update(cx, |s, cx| {
            s.set_items(layout.open_modes.clone(), window, cx);
            s.set_selected_index(Some(IndexPath::new(keep.unwrap_or(0))), window, cx);
        });
        self.file_path.update(cx, |s, cx| {
            s.set_placeholder(file_placeholder(engine), window, cx)
        });
        let mode = self.tls.read(cx).selected_value().copied();
        let keep = layout
            .tls_modes
            .iter()
            .position(|m| Some(m.as_str()) == mode)
            // verify-ca is not offered here: the nearest mode that still verifies is verify-full.
            .or_else(|| {
                layout
                    .tls_modes
                    .iter()
                    .position(|m| *m == TlsMode::VerifyFull)
            })
            .unwrap_or(0);
        let names: Vec<&'static str> = layout.tls_modes.iter().map(|m| m.as_str()).collect();
        self.tls.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            s.set_selected_index(Some(IndexPath::new(keep)), window, cx);
        });
        if !self.tabs().contains(&self.tab) {
            self.tab = FormTab::Connection;
        }
        cx.notify();
    }

    fn layout(&self) -> FormLayout {
        if self.ddl_chosen {
            return FormLayout::for_ddl_folder();
        }
        FormLayout::for_capabilities(self.engine.capabilities())
    }

    /// The tabs the current engine has, in order.
    fn tabs(&self) -> Vec<FormTab> {
        let layout = self.layout();
        if layout.ddl_fields {
            return vec![FormTab::Connection];
        }
        if layout.server_fields {
            vec![
                FormTab::Connection,
                FormTab::Security,
                FormTab::Proxy,
                FormTab::Session,
            ]
        } else {
            vec![FormTab::Connection, FormTab::Session]
        }
    }

    #[cfg(test)]
    pub fn tabs_for_test(&self) -> Vec<FormTab> {
        self.tabs()
    }

    /// What picking `dialect` in the list does.
    #[cfg(test)]
    pub fn choose_dialect_for_test(&mut self, dialect: EngineKind, cx: &mut Context<Self>) {
        self.dialect_select.update(cx, |_, cx| {
            cx.emit(SelectEvent::Confirm(Some(dialect.display_name())))
        });
    }

    /// What the Choose… button does.
    #[cfg(test)]
    pub fn choose_folder_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browse(PathField::DdlFolder, window, cx);
    }

    #[cfg(test)]
    pub fn tab_for_test(&self) -> FormTab {
        self.tab
    }

    #[cfg(test)]
    pub fn show_tab_for_test(&mut self, tab: FormTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    #[cfg(test)]
    pub fn set_engine_for_test(
        &mut self,
        engine: EngineKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_engine(engine, window, cx);
    }

    #[cfg(test)]
    pub fn layout_for_test(&self) -> FormLayout {
        self.layout()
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

    /// Apply a pasted URL. Text that is not a connection URL stays in the box without an error
    /// (it may be something else; Enter still says why it fails), but a `postgres(ql)://` URL that
    /// is rejected, say for a mistyped `sslmode`, says why at once: otherwise the paste seems to
    /// do nothing.
    fn paste_url_quietly(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = Self::text(&self.url, cx);
        let scheme = url.trim_start().to_ascii_lowercase();
        let is_url = scheme.starts_with("postgres://") || scheme.starts_with("postgresql://");
        if is_url || self.values(cx).apply_url(&url).is_ok() {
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
                let segments = url_segments(url.trim())
                    .into_iter()
                    .map(|mut s| {
                        if s.part == UrlPart::Password {
                            s.text = MASKED_PASSWORD.into();
                        }
                        s
                    })
                    .collect();
                self.pasted = Some(Pasted {
                    segments,
                    values: self.values(cx),
                });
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
        let mut v = self.values(cx);
        // A folder has no password: one typed for another type is not kept.
        if v.ddl.is_some() {
            v.password.clear();
            v.save_password = false;
        }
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
                in_workspace: self.in_workspace == Some(true),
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

    #[cfg(all(test, unix))]
    pub fn test_result_for_test(&self) -> Option<bool> {
        self.test_result.as_ref().map(Result::is_ok)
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
        let folder = matches!(field, PathField::DdlFolder);
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(if folder {
                t!("connections-form-select-folder").into()
            } else {
                t!("connections-form-select-file").into()
            }),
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
            PathField::DdlFolder => &self.ddl_path,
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
        let name = self.engine.default_file_name();
        let rx = cx.prompt_for_new_path(&dir, name);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                this.update_in(cx, |this, window, cx| {
                    this.pick_file(p, FileMode::Create, window, cx)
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
        mode: FileMode,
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

/// An example path in the empty "Database file" field.
fn file_placeholder(engine: EngineKind) -> String {
    format!(
        "/path/to/{}",
        engine.default_file_name().unwrap_or("database")
    )
}

// ---- layout pieces -------------------------------------------------------------------------

/// A labelled control that shares its row with others.
#[track_caller]
fn field(label: impl Into<SharedString>, body: impl IntoElement, cx: &gpui_kit::App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(ui::space::XS)
        .child(ui::caption(label, cx))
        .child(body)
}

/// [`field`] for a control the pasted URL filled: a dot in the URL part's colour beside the label,
/// matching the colour of that part in the URL shown above. Label and border stay neutral, so the
/// colours never read as validation states.
#[track_caller]
fn marked(
    label: impl Into<SharedString>,
    tint: Option<Hsla>,
    body: impl IntoElement,
    cx: &gpui_kit::App,
) -> Div {
    let Some(color) = tint else {
        return field(label, body, cx);
    };
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(ui::space::XS)
        .child(
            h_flex()
                .gap(ui::space::XS)
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(ui::caption(label, cx)),
        )
        .child(body)
}

/// Fields side by side.
fn row() -> Div {
    h_flex().w_full().gap(ui::space::LG).items_start()
}

/// The title of a group of fields inside a tab, with a hairline beside it.
fn group(title: String, cx: &gpui_kit::App) -> Div {
    h_flex()
        .pt(ui::space::XS)
        .gap(ui::space::SM)
        .child(
            div()
                .flex_shrink_0()
                .text_size(ui::text::SM)
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(title),
        )
        .child(div().flex_1().h(px(1.)).bg(cx.theme().border))
}

/// A short explanation under a control.
fn note(text: impl Into<SharedString>, color: gpui_kit::Hsla) -> Div {
    div()
        .text_size(ui::text::SM)
        .text_color(color)
        .child(text.into())
}

impl ConnectionForm {
    #[track_caller]
    fn file_row(
        &self,
        id: &'static str,
        label: String,
        state: &Entity<InputState>,
        which: PathField,
        tint: Option<Hsla>,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = label.clone();
        marked(
            label,
            tint,
            h_flex()
                .gap(ui::space::SM)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(state).aria_label(name)),
                )
                .child(
                    Button::new(id)
                        .outline()
                        .label(t!("connections-form-browse"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.browse(which, window, cx)),
                        ),
                ),
            cx,
        )
    }

    /// The "what are you connecting to" switch at the top: segments in one bordered pill, so
    /// it takes one short row. The captions are tooltips.
    fn type_switch(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme();
        let (primary, border, hover, muted_fg) =
            (t.primary, t.border, t.list_hover, t.muted_foreground);
        // `None` is the DDL folder.
        let current = (!self.ddl_chosen).then_some(self.engine);
        let segment = |id: &'static str,
                       choice: Option<EngineKind>,
                       icons: Vec<AnyElement>,
                       title: String,
                       caption: String,
                       cx: &mut Context<Self>| {
            let selected = current == choice;
            h_flex()
                .id(id)
                .h(px(28.))
                .px(ui::space::MD)
                .gap(ui::space::XS)
                .rounded(ui::RADIUS)
                .cursor_pointer()
                .text_size(ui::text::MD)
                .map(|el| {
                    if selected {
                        el.bg(crate::theme::tint(primary, 0.14, cx))
                            .text_color(primary)
                            .font_semibold()
                    } else {
                        el.text_color(muted_fg).hover(move |s| s.bg(hover))
                    }
                })
                .children(icons)
                .child(title)
                .tooltip(move |window, cx| Tooltip::new(caption.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| match choice {
                    Some(engine) => this.set_engine(engine, window, cx),
                    None => this.choose_ddl_folder(cx),
                }))
        };
        let icons = |engines: &[EngineKind]| -> Vec<AnyElement> {
            engines
                .iter()
                .map(|e| EngineIcon::new(*e, rems(0.875)).into_any_element())
                .collect()
        };
        let server = segment(
            "type-server",
            Some(EngineKind::Postgres),
            icons(&[EngineKind::Postgres, EngineKind::Cockroach]),
            t!("connections-form-type-server"),
            t!("connections-form-type-server-caption"),
            cx,
        );
        let mysql = segment(
            "type-mysql",
            Some(EngineKind::MySql),
            icons(&[EngineKind::MySql, EngineKind::MariaDb]),
            t!("connections-form-type-mysql"),
            t!("connections-form-type-mysql-caption"),
            cx,
        );
        let file = segment(
            "type-file",
            Some(EngineKind::Sqlite),
            icons(&[EngineKind::Sqlite]),
            t!("connections-form-type-file"),
            t!("connections-form-type-file-caption"),
            cx,
        );
        let duckdb = segment(
            "type-duckdb",
            Some(EngineKind::DuckDb),
            icons(&[EngineKind::DuckDb]),
            t!("connections-form-type-duckdb"),
            t!("connections-form-type-duckdb-caption"),
            cx,
        );
        let ddl = segment(
            "type-ddl",
            None,
            vec![
                Icon::new(IconName::FolderOpen)
                    .size_3p5()
                    .into_any_element(),
            ],
            t!("ddl-folder"),
            t!("connections-form-type-ddl-caption"),
            cx,
        );
        h_flex().child(
            h_flex()
                .gap(px(2.))
                .p(px(2.))
                .rounded(ui::RADIUS)
                .border_1()
                .border_color(border)
                .child(server)
                .child(mysql)
                .child(file)
                .child(duckdb)
                .child(ddl),
        )
    }

    fn tints(&self, cx: &gpui_kit::App) -> Tints {
        let Some(p) = self.pasted.as_ref().filter(|_| self.layout().server_fields) else {
            return Tints::default();
        };
        let (now, then) = (self.values(cx), &p.values);
        let tint = |part: UrlPart, unchanged: bool| {
            (unchanged && p.segments.iter().any(|s| s.part == part))
                .then(|| part_color(part, cx))
                .flatten()
        };
        Tints {
            host: tint(UrlPart::Host, now.host == then.host),
            port: tint(UrlPart::Port, now.port == then.port),
            database: tint(UrlPart::Database, now.database == then.database),
            user: tint(UrlPart::User, now.user == then.user),
            password: tint(
                UrlPart::Password,
                !now.password.is_empty() && now.password == then.password,
            ),
            tls: tint(
                UrlPart::Tls,
                (
                    &now.tls_mode,
                    &now.ca_path,
                    &now.client_cert,
                    &now.client_key,
                ) == (
                    &then.tls_mode,
                    &then.ca_path,
                    &then.client_cert,
                    &then.client_key,
                ),
            ),
        }
    }

    #[cfg(test)]
    pub fn tinted_fields_for_test(&self, cx: &gpui_kit::App) -> Vec<&'static str> {
        let t = self.tints(cx);
        [
            ("host", t.host),
            ("port", t.port),
            ("database", t.database),
            ("user", t.user),
            ("password", t.password),
            ("tls", t.tls),
        ]
        .into_iter()
        .filter_map(|(name, c)| c.map(|_| name))
        .collect()
    }

    #[cfg(test)]
    pub fn pasted_text_for_test(&self) -> Option<String> {
        self.pasted
            .as_ref()
            .map(|p| p.segments.iter().map(|s| s.text.as_str()).collect())
    }

    /// Drop the shown URL and put the cursor in the empty paste box (the fields keep their values).
    pub fn paste_another(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pasted = None;
        self.url.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// The last pasted URL, coloured by part, in place of the paste box: one row, the height of an
    /// input, so the form does not grow when a URL is applied.
    fn pasted_url(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.pasted.as_ref()?;
        let mut text = String::new();
        let mut highlights = Vec::new();
        for s in &p.segments {
            let start = text.len();
            text.push_str(&s.text);
            if let Some(color) = part_color(s.part, cx) {
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(color),
                        ..HighlightStyle::default()
                    },
                ));
            }
        }
        let t = cx.theme();
        Some(
            h_flex()
                .gap(ui::space::SM)
                .pl(ui::space::MD)
                .pr(ui::space::XS)
                .py(px(3.))
                .rounded(ui::RADIUS)
                .border_1()
                .border_color(t.border)
                .bg(t.muted.opacity(0.4))
                .child(
                    Icon::new(IconName::Link)
                        .size_3p5()
                        .flex_shrink_0()
                        .text_color(t.muted_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(t.mono_font_family.clone())
                        .text_size(ui::text::SM)
                        .text_color(t.muted_foreground)
                        .child(StyledText::new(text).with_highlights(highlights)),
                )
                .child(
                    ui::icon_button(
                        "paste-another",
                        IconName::X,
                        t!("connections-form-paste-another"),
                    )
                    .xsmall()
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.paste_another(window, cx))),
                ),
        )
    }

    /// The environment as a row of chips: one click, and the colour is visible before saving.
    fn environment_chips(&self, cx: &mut Context<Self>) -> Div {
        let chips = ENV_CHOICES.into_iter().enumerate().map(|(i, tag)| {
            let t = cx.theme();
            let selected = self.color == tag;
            let (primary, border, hover) = (t.primary, t.border, t.list_hover);
            let label = t!(match tag {
                EnvTag::Dev => "connections-env-dev",
                EnvTag::Staging => "connections-env-staging",
                EnvTag::Prod => "connections-env-prod",
                EnvTag::None | EnvTag::Custom(_) => "connections-env-none",
            });
            h_flex()
                .id(("env", i))
                .h(px(28.))
                .px(ui::space::SM)
                .gap(ui::space::XS)
                .rounded(ui::RADIUS)
                .border_1()
                .cursor_pointer()
                .text_size(ui::text::MD)
                .map(|el| {
                    if selected {
                        el.border_color(primary)
                            .bg(crate::theme::tint(primary, 0.08, cx))
                    } else {
                        el.border_color(border).hover(move |s| s.bg(hover))
                    }
                })
                .children(
                    env_color(tag, cx)
                        .map(|c| div().size(px(8.)).rounded_full().flex_shrink_0().bg(c)),
                )
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = tag;
                    cx.notify();
                }))
        });
        h_flex().gap(ui::space::XS).flex_wrap().children(chips)
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> Div {
        let customised = self.values(cx).customised();
        let tls_tint = self.tints(cx).tls;
        let accent = cx.theme().primary;
        let tabs = self.tabs().into_iter().map(|tab| {
            let (id, icon, label, changed) = match tab {
                FormTab::Connection => (
                    "tab-connection",
                    IconName::Database,
                    t!("connections-form-tab-connection"),
                    false,
                ),
                FormTab::Security => (
                    "tab-security",
                    IconName::ShieldCheck,
                    t!("connections-form-tab-security"),
                    customised.security || tls_tint.is_some(),
                ),
                FormTab::Proxy => (
                    "tab-proxy",
                    IconName::Waypoints,
                    t!("connections-form-tab-proxy"),
                    customised.proxy,
                ),
                FormTab::Session => (
                    "tab-session",
                    IconName::SlidersHorizontal,
                    t!("connections-form-tab-session"),
                    customised.session,
                ),
            };
            ui::strip_tab(id, icon, label, self.tab == tab, cx)
                // A dot says the tab holds settings beyond the defaults, without opening it.
                // On Security it takes the TLS colour of the pasted URL when the URL set TLS.
                .children(changed.then(|| {
                    let color = match tab {
                        FormTab::Security => tls_tint.unwrap_or(accent),
                        _ => accent,
                    };
                    div().size(px(6.)).rounded_full().bg(color).flex_shrink_0()
                }))
                .when(changed, |el| {
                    el.tooltip(|window, cx| {
                        Tooltip::new(t!("connections-form-tab-changed")).build(window, cx)
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        });
        h_flex()
            .h(ui::TAB_HEIGHT)
            .border_b_1()
            .border_color(cx.theme().border)
            .children(tabs)
    }
}

// ---- tabs ----------------------------------------------------------------------------------

impl ConnectionForm {
    fn connection_tab(&self, cx: &mut Context<Self>) -> Div {
        let layout = self.layout();
        let mut col = v_flex().gap(ui::space::MD).child(field(
            t!("connections-form-name"),
            Input::new(&self.name).aria_label(t!("connections-form-name")),
            cx,
        ));
        col = if layout.ddl_fields {
            self.ddl_folder_fields(col, cx)
        } else if layout.server_fields {
            self.server_fields(col, cx)
        } else {
            self.file_fields(col, cx)
        };
        col.child(group(t!("connections-form-group-organise"), cx))
            .child(
                row()
                    .child(field(
                        t!("connections-form-folder"),
                        self.folder_field(cx),
                        cx,
                    ))
                    .child(field(
                        t!("connections-form-environment"),
                        self.environment_chips(cx),
                        cx,
                    )),
            )
            // Nothing runs against a folder, so there is nothing to make read-only.
            .children((!layout.ddl_fields).then(|| {
                Switch::new("read-only")
                    .label(t!("connections-form-read-only"))
                    .checked(self.read_only)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.read_only = *v;
                        cx.notify();
                    }))
            }))
    }

    fn ddl_folder_fields(&self, col: Div, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        col.child(field(
            t!("connections-form-ddl-path"),
            h_flex()
                .gap(ui::space::SM)
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&self.ddl_path).aria_label(t!("connections-form-ddl-path")),
                    ),
                )
                .child(
                    Button::new("choose-ddl-folder")
                        .outline()
                        .label(t!("connections-form-choose"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.browse(PathField::DdlFolder, window, cx)
                        })),
                ),
            cx,
        ))
        .child(
            row()
                .child(field(
                    t!("connections-form-dialect"),
                    Select::new(&self.dialect_select),
                    cx,
                ))
                .child(field(
                    t!("connections-form-schema"),
                    v_flex()
                        .gap(ui::space::XS)
                        .child(
                            Input::new(&self.ddl_schema).aria_label(t!("connections-form-schema")),
                        )
                        .child(note(t!("connections-form-schema-note"), muted)),
                    cx,
                )),
        )
        .child(field(
            t!("connections-form-read-first"),
            v_flex()
                .gap(ui::space::XS)
                .child(
                    div()
                        .h(px(70.))
                        .child(Editor::new(&self.read_first).h(gpui_kit::relative(1.))),
                )
                .child(note(t!("connections-form-read-first-note"), muted)),
            cx,
        ))
    }

    fn server_fields(&self, col: Div, cx: &mut Context<Self>) -> Div {
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let source = self.auth_source_name(cx);
        let tints = self.tints(cx);
        let mut sign_in = row().child(field(
            t!("connections-form-password-from"),
            Select::new(&self.auth_source),
            cx,
        ));
        let mut notes = v_flex().gap(ui::space::XS);
        if source == AUTH_SOURCES[0] {
            sign_in = sign_in.child(marked(
                t!("connections-form-password"),
                tints.password,
                Input::new(&self.password).aria_label(t!("connections-form-password")),
                cx,
            ));
            notes = notes.child(
                Checkbox::new("save-password")
                    .label(t!("connections-form-save-password"))
                    .checked(self.save_password)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.save_password = *v;
                        cx.notify();
                    })),
            );
            if !self.keychain_persistent {
                notes = notes.child(note(t!("connections-form-no-keychain"), warning));
            }
        } else if source == AUTH_SOURCES[4] || source == AUTH_SOURCES[5] {
            let env = source == AUTH_SOURCES[4];
            sign_in = sign_in.child(field(
                if env {
                    t!("connections-form-variable")
                } else {
                    t!("connections-form-command")
                },
                Input::new(&self.auth_detail).aria_label(if env {
                    t!("connections-form-variable")
                } else {
                    t!("connections-form-command")
                }),
                cx,
            ));
            notes = notes.child(note(
                if env {
                    t!("connections-form-variable-note")
                } else {
                    t!("connections-form-command-note")
                },
                muted,
            ));
        } else {
            sign_in = sign_in.child(div().flex_1());
            notes = notes.child(note(
                match source {
                    s if s == AUTH_SOURCES[1] => t!("connections-form-ask-every-time-note"),
                    s if s == AUTH_SOURCES[2] => t!("connections-form-ask-once-note"),
                    s if s == MY_CNF_SOURCE => t!("connections-form-my-cnf-note"),
                    _ => t!("connections-form-pgpass-note"),
                },
                muted,
            ));
        }
        col.child(
            row()
                .child(marked(
                    t!("connections-form-host"),
                    tints.host,
                    Input::new(&self.host).aria_label(t!("connections-form-host")),
                    cx,
                ))
                .child(
                    marked(
                        t!("connections-form-port"),
                        tints.port,
                        Input::new(&self.port).aria_label(t!("connections-form-port")),
                        cx,
                    )
                    .flex_none()
                    .w(px(120.)),
                ),
        )
        .child(
            row()
                .child(marked(
                    t!("connections-form-database"),
                    tints.database,
                    Input::new(&self.database).aria_label(t!("connections-form-database")),
                    cx,
                ))
                .child(marked(
                    t!("connections-form-user"),
                    tints.user,
                    Input::new(&self.user).aria_label(t!("connections-form-user")),
                    cx,
                )),
        )
        .children(self.layout().socket_field.then(|| {
            field(
                t!("connections-form-socket"),
                v_flex()
                    .gap(ui::space::XS)
                    .child(Input::new(&self.socket).aria_label(t!("connections-form-socket")))
                    .child(note(t!("connections-form-socket-note"), muted)),
                cx,
            )
        }))
        .child(group(t!("connections-form-group-sign-in"), cx))
        .child(sign_in)
        .child(notes)
    }

    fn file_fields(&self, col: Div, cx: &mut Context<Self>) -> Div {
        let values = self.values(cx);
        let shows_path = values.shows_file_path();
        let recent_files = recent_files_for(values.engine, &self.recent_files);
        let mut col = col;
        if shows_path {
            col = col.child(field(
                t!("connections-form-file"),
                h_flex()
                    .gap(ui::space::SM)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.file_path)))
                    .child(
                        Button::new("browse-db")
                            .outline()
                            .label(t!("connections-form-browse"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse(PathField::Database, window, cx)
                            })),
                    )
                    .child(
                        Button::new("new-db")
                            .outline()
                            .icon(IconName::Plus)
                            .label(t!("connections-form-new-file"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_database_file(window, cx)
                            })),
                    ),
                cx,
            ));
        }
        col = col.child(
            row()
                .child(field(
                    t!("connections-form-open"),
                    Select::new(&self.open_mode),
                    cx,
                ))
                .child(div().flex_1()),
        );
        if !shows_path {
            let muted = cx.theme().muted_foreground;
            col = col.child(note(t!("connections-form-memory-note"), muted));
        }
        if shows_path && !recent_files.is_empty() {
            let recent = recent_files.iter().enumerate().map(|(i, p)| {
                let path = p.clone();
                Button::new(("recent-db", i))
                    .ghost()
                    .xsmall()
                    .icon(IconName::FileBox)
                    .label(p.to_string_lossy().into_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_file(path.clone(), FileMode::ReadWrite, window, cx)
                    }))
            });
            col = col.child(field(
                t!("connections-form-recent"),
                v_flex().items_start().children(recent),
                cx,
            ));
        }
        col
    }

    fn security_tab(&self, cx: &mut Context<Self>) -> Div {
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let mode = self.values(cx).tls_mode;
        let tls_tint = self.tints(cx).tls;
        let explain = match mode {
            TlsMode::Require | TlsMode::Prefer => {
                note(t!("connections-form-tls-unverified"), warning)
            }
            TlsMode::Disable => note(t!("connections-form-tls-off"), warning),
            _ => note(t!("connections-form-tls-verified"), muted),
        };
        v_flex()
            .gap(ui::space::MD)
            .child(
                row()
                    .child(marked(
                        t!("connections-form-tls-mode"),
                        tls_tint,
                        Select::new(&self.tls),
                        cx,
                    ))
                    .child(div().flex_1()),
            )
            .child(explain)
            .child(group(t!("connections-form-group-certificates"), cx))
            .child(self.file_row(
                "browse-ca",
                t!("connections-form-ca"),
                &self.ca.clone(),
                PathField::Ca,
                tls_tint.filter(|_| !self.values(cx).ca_path.is_empty()),
                cx,
            ))
            .child(self.file_row(
                "browse-cert",
                t!("connections-form-cert"),
                &self.cert.clone(),
                PathField::Cert,
                tls_tint.filter(|_| !self.values(cx).client_cert.is_empty()),
                cx,
            ))
            .child(self.file_row(
                "browse-key",
                t!("connections-form-key"),
                &self.key.clone(),
                PathField::Key,
                tls_tint.filter(|_| !self.values(cx).client_key.is_empty()),
                cx,
            ))
            .child(note(t!("connections-form-cert-note"), muted))
    }

    fn proxy_tab(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let routed = self.route.read(cx).selected_value().copied() != Some(ROUTES[0]);
        let col = v_flex().gap(ui::space::MD).child(
            row()
                .child(field(
                    t!("connections-form-route"),
                    Select::new(&self.route),
                    cx,
                ))
                .child(div().flex_1()),
        );
        if !routed {
            return col.child(note(t!("connections-form-direct-note"), muted));
        }
        col.child(field(
            t!("connections-form-proxy-address"),
            Input::new(&self.proxy_addr).aria_label(t!("connections-form-proxy-address")),
            cx,
        ))
        .child(
            row()
                .child(field(
                    t!("connections-form-proxy-user"),
                    Input::new(&self.proxy_user).aria_label(t!("connections-form-proxy-user")),
                    cx,
                ))
                .child(field(
                    t!("connections-form-proxy-password"),
                    Input::new(&self.proxy_password)
                        .aria_label(t!("connections-form-proxy-password")),
                    cx,
                )),
        )
        .child(note(t!("connections-form-proxy-note"), muted))
    }

    fn session_tab(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let script = field(
            t!("connections-form-startup-script"),
            v_flex()
                .gap(ui::space::XS)
                .child(
                    div()
                        .h(px(110.))
                        .child(Editor::new(&self.startup_script).h(gpui_kit::relative(1.))),
                )
                .child(note(t!("connections-form-startup-script-note"), muted)),
            cx,
        );
        let layout = self.layout();
        if !layout.server_fields {
            return v_flex().gap(ui::space::MD).child(script);
        }
        let mut col = v_flex().gap(ui::space::MD);
        let mut timeouts = row();
        if layout.statement_timeout {
            timeouts = timeouts.child(field(
                t!("connections-form-statement-timeout"),
                Input::new(&self.statement_timeout)
                    .aria_label(t!("connections-form-statement-timeout")),
                cx,
            ));
        }
        if layout.pg_session_fields {
            timeouts = timeouts.child(field(
                t!("connections-form-lock-timeout"),
                Input::new(&self.lock_timeout).aria_label(t!("connections-form-lock-timeout")),
                cx,
            ));
        }
        col = col.child(timeouts);
        let mut second = row();
        if layout.pg_session_fields {
            second = second.child(field(
                t!("connections-form-idle-timeout"),
                Input::new(&self.idle_tx_timeout).aria_label(t!("connections-form-idle-timeout")),
                cx,
            ));
        }
        col = col
            .child(second.child(field(
                t!("connections-form-keepalive"),
                Input::new(&self.keepalive).aria_label(t!("connections-form-keepalive")),
                cx,
            )))
            .child(note(t!("connections-form-seconds-note"), muted));
        if layout.pg_session_fields {
            col = col
                .child(field(
                    t!("connections-form-app-suffix"),
                    Input::new(&self.app_suffix).aria_label(t!("connections-form-app-suffix")),
                    cx,
                ))
                .child(field(
                    t!("connections-form-extra-settings"),
                    div()
                        .h(px(70.))
                        .child(Editor::new(&self.extra_sets).h(gpui_kit::relative(1.))),
                    cx,
                ))
                .child(script);
        }
        col
    }

    /// The line under the dialog's title.
    fn subtitle(&self) -> Option<String> {
        if !self.is_new {
            return Some(t!("connections-form-edit-subtitle"));
        }
        // It is about passwords, which a DDL folder has none of.
        (!self.ddl_chosen).then(|| t!("connections-form-new-subtitle"))
    }

    #[cfg(test)]
    pub fn subtitle_for_test(&self) -> Option<String> {
        self.subtitle()
    }

    /// Error, test result and the Test / Cancel / Save buttons. The owner puts them in the dialog's
    /// footer, which stays in view while the rest scrolls (in a short window, or with a pasted URL
    /// shown), whichever tab is open.
    pub fn footer(&self, cx: &mut Context<Self>) -> Div {
        let t = cx.theme();
        let (muted, danger, success) = (t.muted_foreground, t.danger, t.success);
        // The icon sits in a box one text line high, so it is centred on the first line however
        // many lines a long error wraps to.
        let line = px(20.);
        let status_line = |icon: IconName, color, text: SharedString| {
            h_flex()
                .gap(ui::space::SM)
                .items_start()
                .child(
                    h_flex()
                        .h(line)
                        .flex_shrink_0()
                        .items_center()
                        .child(Icon::new(icon).size_4().text_color(color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(line)
                        .text_color(color)
                        .child(text),
                )
        };
        let mut status = v_flex().gap(ui::space::XS);
        if let Some(e) = &self.error {
            status = status.child(status_line(IconName::CircleX, danger, e.clone()));
        }
        match &self.test_result {
            Some(Ok(msg)) => {
                status = status.child(status_line(IconName::CircleCheck, success, msg.clone()))
            }
            Some(Err((title, details))) => {
                status = status
                    .child(status_line(IconName::CircleX, danger, title.clone()))
                    .child(
                        div()
                            .pl(px(24.))
                            .text_size(ui::text::XS)
                            .text_color(muted)
                            .child(details.clone()),
                    );
            }
            None => {}
        }
        // Secondary actions on the left, the primary one last on the right (ADR-032).
        v_flex()
            .gap(ui::space::SM)
            .pt(ui::space::MD)
            .border_t_1()
            .border_color(t.border)
            .child(status)
            .children(self.save_in_choice(cx))
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(
                        Button::new("test")
                            .outline()
                            .icon(IconName::PlugZap)
                            .loading(self.testing)
                            .label(if self.testing {
                                t!("connections-form-testing")
                            } else {
                                t!("connections-form-test")
                            })
                            .disabled(self.testing)
                            .on_click(cx.listener(|this, _, _, cx| this.test(cx))),
                    )
                    .child(ui::spacer())
                    .child(
                        Button::new("cancel")
                            .ghost()
                            .label(t!("connections-cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                    )
                    .child(
                        Button::new("save")
                            .primary()
                            .icon(IconName::Check)
                            .label(if self.is_new {
                                t!("connections-form-save-new")
                            } else {
                                t!("connections-form-save")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }
}

impl Render for ConnectionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let networked = self.layout().server_fields;
        let muted = cx.theme().muted_foreground;
        let body: AnyElement = match self.tab {
            FormTab::Connection => self.connection_tab(cx).into_any_element(),
            FormTab::Security => self.security_tab(cx).into_any_element(),
            FormTab::Proxy => self.proxy_tab(cx).into_any_element(),
            FormTab::Session => self.session_tab(cx).into_any_element(),
        };
        let types = self.type_switch(cx);
        let url = networked.then(|| match self.pasted_url(cx) {
            Some(pasted) => pasted,
            None => v_flex()
                .gap(ui::space::XS)
                .child(
                    Input::new(&self.url)
                        .prefix(Icon::new(IconName::Link).size_3p5().text_color(muted)),
                )
                .children(
                    self.url_error
                        .as_ref()
                        .map(|e| note(e.clone(), cx.theme().danger)),
                ),
        });
        v_flex()
            .id("connection-form")
            .w_full()
            .gap(ui::space::MD)
            .children(self.subtitle().map(|text| ui::caption(text, cx)))
            .child(types)
            .children(url)
            .child(self.tab_strip(cx))
            .child(
                div()
                    .id("connection-form-body")
                    .h(px(BODY_HEIGHT))
                    .overflow_y_scroll()
                    .pr(ui::space::XS)
                    .child(body),
            )
    }
}
