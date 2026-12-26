//! "Search data…" (Phase 13i, NAV-4): find a value in every table of the chosen schemas and open
//! the matching rows. The queries are `saveslot_core::data_search`'s; the search runs in
//! `saveslot_pg::search` on sessions of its own, as many as the connection's session limit
//! allows, and the results fill in table by table. Cancel stops it at once.
//!
//! The main window keeps the view, so closing the dialog to look at a row and opening "Search
//! data…" again shows the same results.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use saveslot_core::data_search::{
    ExtraTypes, SearchMode, SearchSpec, hit_filters, is_searched_relation, name_matches, snippet,
};
use saveslot_core::{ConnectionProfile, EngineKind, RelationRef, Secret, ValueFilter};
use saveslot_pg::SessionHandle;
use saveslot_pg::search::{SearchProgress, TableHits, cancel_search, search_tables};

use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

/// Rows read per table unless changed.
const DEFAULT_PER_TABLE: usize = 20;

pub enum DataSearchEvent {
    /// Show `target` filtered to one hit.
    Open {
        target: RelationRef,
        filters: Vec<ValueFilter>,
    },
}

enum Phase {
    Idle,
    Listing,
    Searching { total: usize },
    Done { total: usize, cancelled: bool },
}

pub struct DataSearchView {
    profile: ConnectionProfile,
    password: Option<Secret>,
    engine: EngineKind,
    database: String,
    text: Entity<InputState>,
    tables: Entity<InputState>,
    per_table: Entity<InputState>,
    mode: SearchMode,
    case_sensitive: bool,
    types: ExtraTypes,
    /// Schemas offered, and those chosen.
    schemas: Vec<String>,
    chosen: BTreeSet<String>,
    phase: Phase,
    progress: Option<Arc<SearchProgress>>,
    sessions: Vec<SessionHandle>,
    hits: Vec<TableHits>,
    /// The text the shown results were found with (for previews).
    searched: Option<SearchSpec>,
    error: Option<String>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<DataSearchEvent> for DataSearchView {}

impl DataSearchView {
    pub fn new(
        conns: &Entity<ProfileConnections>,
        database: &str,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (profile, password, engine) = {
            let c = conns.read(cx);
            let (p, pw) = c.connection_params(database);
            (p, pw, c.session.info().engine)
        };
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("Text to find"));
        let mut subs = Vec::new();
        subs.push(
            cx.subscribe_in(&text, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.start(cx);
                }
            }),
        );
        let mut v = Self {
            profile,
            password,
            engine,
            database: database.to_owned(),
            text,
            tables: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Tables, comma-separated, * allowed (all when empty)")
            }),
            per_table: cx
                .new(|cx| InputState::new(window, cx).default_value(DEFAULT_PER_TABLE.to_string())),
            mode: SearchMode::Contains,
            case_sensitive: false,
            types: ExtraTypes::default(),
            schemas: Vec::new(),
            chosen: schema.into_iter().collect(),
            phase: Phase::Idle,
            progress: None,
            sessions: Vec::new(),
            hits: Vec::new(),
            searched: None,
            error: None,
            _subs: subs,
            _tasks: Vec::new(),
        };
        v.load_schemas(cx);
        v
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    /// Preselect `schema` (from the schema's menu) when the view is opened again.
    pub fn choose_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        if let Some(s) = schema {
            self.chosen = [s].into();
            cx.notify();
        }
    }

    fn connect(
        &self,
        cx: &App,
    ) -> impl std::future::Future<Output = Result<SessionHandle, String>> + use<> {
        let runtime = cx.global::<AppState>().runtime.clone();
        let (p, pw) = (self.profile.clone(), self.password.clone());
        async move {
            crate::op_log::connect_in(&runtime, &p, pw, &ActionTag::new(t!("action-search-data")))
                .await
                .map_err(|e| e.to_string())
        }
    }

    fn load_schemas(&mut self, cx: &mut Context<Self>) {
        let connect = self.connect(cx);
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = async {
                let s = connect.await?;
                let r = s.list_schemas().await.map_err(|e| e.to_string());
                s.close();
                r
            }
            .await;
            this.update(cx, |v, cx| {
                match result {
                    Ok(list) => {
                        v.schemas = list
                            .into_iter()
                            .filter(|s| !s.is_system)
                            .map(|s| s.name)
                            .collect();
                        if v.chosen.is_empty() {
                            v.chosen = v.schemas.iter().cloned().collect();
                        }
                    }
                    Err(e) => v.error = Some(format!("The schemas could not be listed: {e}")),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn running(&self) -> bool {
        matches!(self.phase, Phase::Listing | Phase::Searching { .. })
    }

    fn spec(&self, cx: &App) -> Result<SearchSpec, String> {
        let per = self.per_table.read(cx).value().trim().to_owned();
        let max_per_table = per
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .ok_or("Rows per table must be a number from 1 to 1000.")?;
        let spec = SearchSpec {
            text: self.text.read(cx).value().to_string(),
            mode: self.mode,
            case_sensitive: self.case_sensitive,
            types: self.types,
            max_per_table,
        };
        spec.check(self.engine).map_err(|e| {
            let t = e.to_string();
            let mut c = t.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>() + ".")
                .unwrap_or_default()
        })?;
        Ok(spec)
    }

    /// Start a search with what the window says.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        let spec = match self.spec(cx) {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        if self.chosen.is_empty() {
            self.error = Some("Choose at least one schema.".into());
            cx.notify();
            return;
        }
        let patterns: Vec<String> = self
            .tables
            .read(cx)
            .value()
            .split(',')
            .map(str::to_owned)
            .collect();
        self.error = None;
        self.hits.clear();
        self.searched = Some(spec.clone());
        self.phase = Phase::Listing;
        let progress = Arc::new(SearchProgress::default());
        self.progress = Some(progress.clone());
        let state = cx.global::<AppState>();
        let limit = state.settings.user.connections.max_sessions.max(1);
        let schemas: Vec<String> = self.chosen.iter().cloned().collect();
        let database = self.database.clone();
        let connect = self.connect(cx);
        let more: Vec<_> = (1..limit).map(|_| self.connect(cx)).collect();
        self._tasks.push(cx.spawn(async move |this, cx| {
            // The tables in scope, listed on the first session.
            let first = match connect.await {
                Ok(s) => s,
                Err(e) => {
                    this.update(cx, |v, cx| v.fail(e, cx)).ok();
                    return;
                }
            };
            let mut tables = Vec::new();
            for schema in &schemas {
                match first.list_relations(schema).await {
                    Ok(list) => tables.extend(
                        list.into_iter()
                            .filter(|r| is_searched_relation(r) && name_matches(&patterns, &r.name))
                            .map(|r| (schema.clone(), r.name)),
                    ),
                    Err(e) => {
                        first.close();
                        this.update(cx, |v, cx| v.fail(format!("{schema}: {e}"), cx))
                            .ok();
                        return;
                    }
                }
            }
            let total = tables.len();
            // As many sessions as tables, up to the limit; the first is one of them.
            let mut sessions = vec![first];
            for c in more.into_iter().take(total.saturating_sub(1)) {
                if progress.cancelled() {
                    break;
                }
                if let Ok(s) = c.await {
                    sessions.push(s);
                }
            }
            let ok = this
                .update(cx, |v, cx| {
                    v.sessions = sessions.clone();
                    v.phase = Phase::Searching { total };
                    cx.notify();
                })
                .is_ok();
            if !ok || progress.cancelled() {
                for s in &sessions {
                    s.close();
                }
                this.update(cx, |v, cx| v.finish(total, cx)).ok();
                return;
            }
            let (s2, p2) = (sessions.clone(), progress.clone());
            let job = cx.background_spawn(async move {
                search_tables(&s2, &database, tables, &spec, &p2).await
            });
            let mut job = std::pin::pin!(job);
            let result = loop {
                let timer = cx.background_executor().timer(Duration::from_millis(200));
                match race(job.as_mut(), timer).await {
                    Some(r) => break r,
                    None => {
                        this.update(cx, |v, cx| v.collect(cx)).ok();
                    }
                }
            };
            // Cancelled sessions are idle again; close them all the same.
            for s in &sessions {
                s.close();
            }
            this.update(cx, |v, cx| {
                v.collect(cx);
                if let Err(e) = result {
                    v.error = Some(e.to_string());
                }
                v.finish(total, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn fail(&mut self, e: String, cx: &mut Context<Self>) {
        self.error = Some(e);
        self.phase = Phase::Idle;
        cx.notify();
    }

    fn finish(&mut self, total: usize, cx: &mut Context<Self>) {
        let cancelled = self.progress.as_ref().is_some_and(|p| p.cancelled());
        self.phase = Phase::Done { total, cancelled };
        self.sessions.clear();
        cx.notify();
    }

    fn collect(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.progress {
            let mut new = p.take();
            if !new.is_empty() {
                self.hits.append(&mut new);
                self.hits
                    .sort_by(|a, b| (&a.schema, &a.table).cmp(&(&b.schema, &b.table)));
            }
        }
        cx.notify();
    }

    /// Stop the search: nothing new starts and the running queries are cancelled.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.progress.clone() else {
            return;
        };
        p.cancel.store(true, Ordering::SeqCst);
        let sessions = self.sessions.clone();
        let runtime = cx.global::<AppState>().runtime.clone();
        cx.background_spawn(async move { cancel_search(&runtime, &sessions, &p).await })
            .detach();
        cx.notify();
    }

    fn open_hit(&mut self, table: usize, row: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hits.get(table) else {
            return;
        };
        let Some(desc) = &h.description else { return };
        let filters = hit_filters(desc, &h.locator(), |c| {
            h.value(row, c).map(|v| v.map(str::to_owned))
        });
        cx.emit(DataSearchEvent::Open {
            target: RelationRef {
                database: self.database.clone(),
                schema: h.schema.clone(),
                name: h.table.clone(),
                kind: desc.kind,
            },
            filters,
        });
    }

    /// One line per hit: the row's key, then each searched column where the text shows.
    fn preview(&self, h: &TableHits, row: usize) -> String {
        let spec = self.searched.as_ref();
        let (text, cs) = spec.map_or(("", false), |s| (s.text.as_str(), s.case_sensitive));
        let mut parts: Vec<String> = h
            .key()
            .unwrap_or_default()
            .iter()
            .map(|c| format!("{c} = {}", h.value(row, c).flatten().unwrap_or("NULL")))
            .collect();
        let fold = |s: &str| if cs { s.to_owned() } else { s.to_lowercase() };
        let needle = fold(text);
        let mut shown = 0;
        for c in &h.searched {
            if let Some(Some(v)) = h.value(row, c)
                && (needle.is_empty() || fold(v).contains(&needle) || shown == 0)
            {
                parts.push(format!("{c}: {}", snippet(v, text, cs)));
                shown += 1;
                if shown == 3 {
                    break;
                }
            }
        }
        parts.join(" · ")
    }
}

/// `Some` when `job` finished first, `None` when `timer` did.
async fn race<T>(
    mut job: std::pin::Pin<&mut impl std::future::Future<Output = T>>,
    timer: impl std::future::Future,
) -> Option<T> {
    let mut timer = std::pin::pin!(timer);
    std::future::poll_fn(move |cx| {
        if let std::task::Poll::Ready(v) = job.as_mut().poll(cx) {
            return std::task::Poll::Ready(Some(v));
        }
        timer.as_mut().poll(cx).map(|_| None)
    })
    .await
}

fn flag(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<String>,
    on: bool,
    cx: &mut Context<DataSearchView>,
    set: impl Fn(&mut DataSearchView, bool) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label.into())
        .checked(on)
        .on_click(cx.listener(move |this, v: &bool, _, cx| {
            set(this, *v);
            cx.notify();
        }))
}

#[track_caller]
fn row(label: &'static str) -> gpui_kit::Div {
    h_flex()
        .gap_2()
        .items_start()
        .child(div().w(px(110.)).child(crate::ui::named_label(label)))
}

impl Render for DataSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, accent, border) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().accent,
            cx.theme().border,
        );
        let modes = h_flex()
            .gap_1()
            .children(SearchMode::ALL.iter().enumerate().map(|(i, m)| {
                let m = *m;
                Button::new(("search-mode", i))
                    .small()
                    .ghost()
                    .label(m.label())
                    .selected(self.mode == m)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mode = m;
                        cx.notify();
                    }))
            }));
        let types = h_flex()
            .gap_3()
            .child(flag(
                "case",
                "Match case",
                self.case_sensitive,
                cx,
                |v, b| v.case_sensitive = b,
            ))
            .child(flag(
                "numbers",
                "Numbers",
                self.types.numeric,
                cx,
                |v, b| v.types.numeric = b,
            ))
            .child(flag("uuids", "UUIDs", self.types.uuid, cx, |v, b| {
                v.types.uuid = b
            }))
            .child(flag("json", "JSON", self.types.json, cx, |v, b| {
                v.types.json = b
            }));
        let schemas = h_flex().gap_2().flex_wrap().max_w(px(680.)).children(
            self.schemas.iter().enumerate().map(|(i, s)| {
                let name = s.clone();
                flag(
                    ("schema", i),
                    s.clone(),
                    self.chosen.contains(s),
                    cx,
                    move |v, b| {
                        if b {
                            v.chosen.insert(name.clone());
                        } else {
                            v.chosen.remove(&name);
                        }
                    },
                )
            }),
        );
        let status: SharedString = match &self.phase {
            Phase::Idle => "".into(),
            Phase::Listing => "Listing the tables…".into(),
            Phase::Searching { total } => {
                let done = self
                    .progress
                    .as_ref()
                    .map_or(0, |p| p.done.load(Ordering::Relaxed));
                format!(
                    "Searching… {done} of {total} tables, {} with matches",
                    self.hits.iter().filter(|h| h.error.is_none()).count()
                )
                .into()
            }
            Phase::Done { total, cancelled } => {
                let found = self.hits.iter().filter(|h| h.error.is_none()).count();
                let verb = if *cancelled { "Cancelled" } else { "Done" };
                format!("{verb}: {found} of {total} tables have matches").into()
            }
        };
        let mut results = v_flex()
            .id("search-results")
            .gap_1()
            .max_h(px(360.))
            .overflow_y_scroll()
            .border_1()
            .border_color(border)
            .p_2();
        for (ti, h) in self.hits.iter().enumerate() {
            let head = match &h.error {
                Some(e) => Label::new(format!("{}.{}: {e}", h.schema, h.table)).text_color(danger),
                None => Label::new(format!(
                    "{}.{} — {} row{}{}",
                    h.schema,
                    h.table,
                    h.rows.len(),
                    if h.rows.len() == 1 { "" } else { "s" },
                    if h.more { " (more not shown)" } else { "" }
                )),
            };
            results = results.child(head.id(("search-table", ti)));
            for r in 0..h.rows.len() {
                let line = self.preview(h, r);
                results = results.child(
                    div()
                        .id(("hit", ti * 10_000 + r))
                        .pl_4()
                        .text_size(px(12.))
                        .text_color(accent)
                        .cursor_pointer()
                        .child(line)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_hit(ti, r, cx))),
                );
            }
        }
        let running = self.running();
        let mut body = v_flex()
            .gap_2()
            .w_full()
            .child(row("Find").child(div().w(px(460.)).child(Input::new(&self.text))))
            .child(row("Mode").child(modes))
            .child(row("Also search").child(types))
            .child(row("Schemas").child(schemas))
            .child(row("Tables").child(div().w(px(460.)).child(Input::new(&self.tables))))
            .child(
                row("Rows per table").child(div().w(px(80.)).child(Input::new(&self.per_table))),
            );
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        body = body.child(
            h_flex()
                .gap_2()
                .child(Label::new(status).text_color(muted))
                .child(div().flex_1())
                .child(if running {
                    Button::new("search-stop")
                        .small()
                        .label("Cancel search")
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                } else {
                    Button::new("search-go")
                        .small()
                        .primary()
                        .label("Search")
                        .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                }),
        );
        if !self.hits.is_empty() {
            body = body
                .child(
                    Label::new("Click a row to open its table filtered to it.")
                        .text_color(muted)
                        .text_size(px(12.)),
                )
                .child(results);
        }
        body.child(
            h_flex().child(div().flex_1()).child(
                Button::new("search-close")
                    .small()
                    .label("Close")
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            ),
        )
    }
}

/// Show `view` in a dialog.
pub fn open_data_search(view: Entity<DataSearchView>, window: &mut Window, cx: &mut App) {
    let title = format!("Search data in {}", view.read(cx).database());
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(820.)).child(view.clone())
    });
}

#[cfg(test)]
impl DataSearchView {
    pub fn schemas_loaded_for_test(&self) -> bool {
        !self.schemas.is_empty()
    }

    pub fn set_query_for_test(
        &mut self,
        text: &str,
        tables: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (t, p) = (text.to_owned(), tables.to_owned());
        self.text.update(cx, |i, cx| i.set_value(t, window, cx));
        self.tables.update(cx, |i, cx| i.set_value(p, window, cx));
    }

    pub fn finished_for_test(&self) -> Option<bool> {
        match self.phase {
            Phase::Done { cancelled, .. } => Some(cancelled),
            _ => None,
        }
    }

    pub fn hits_for_test(&self) -> &[TableHits] {
        &self.hits
    }

    pub fn open_hit_for_test(&mut self, table: usize, row: usize, cx: &mut Context<Self>) {
        self.open_hit(table, row, cx);
    }

    pub fn preview_for_test(&self, table: usize, row: usize) -> String {
        self.hits
            .get(table)
            .map(|h| self.preview(h, row))
            .unwrap_or_default()
    }
}
