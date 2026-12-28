//! The *Edit configurations…* dialog (ADR-101): the list on the left, one configuration on the
//! right. It edits a copy; the files are changed only by Save, Delete, and nothing else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use saveslot_core::run_config::{Place, RunConfig, Script, SourceRef, Unfit, script_file_names};
use saveslot_core::{EngineKind, TxMode, dialect_for};
use saveslot_lang::{ParamKind, SqlDialect, find_params, is_secret_parameter};
use saveslot_store::FileError;
use uuid::Uuid;

use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::main_window::MainWindow;
use crate::query_tab::{patterns_for, statements_in};
use crate::run_configs::{
    Listed, RunConfigs, SaveError, ScriptCopy, TabScript, inside, shown_path, source_name,
    source_ref,
};
use crate::state::AppState;
use crate::ui;
use crate::workspace_state;

/// What the dialog opens with.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    /// The one used last, else the first, else a new one.
    List,
    Edit(Place, Uuid),
    /// Not saved yet; with a script that becomes a file when it is.
    New(Box<RunConfig>, Option<ScriptCopy>),
}

type Choice = Entity<SelectState<Vec<String>>>;

/// A data source a configuration can name.
struct Source {
    of: SourceRef,
    name: String,
    /// `None` for one that is gone.
    engine: Option<EngineKind>,
}

/// A parameter with its value, or a value whose parameter is gone.
pub(crate) struct ValueRow {
    pub name: String,
    pub kind: ParamKind,
    pub secret: bool,
    pub null: bool,
    /// Its parameter is in the script, as far as is known.
    pub used: bool,
    pub input: Entity<InputState>,
}

impl ValueRow {
    /// What happens with it.
    pub(crate) fn said(&self, cx: &App) -> String {
        let has_value = self.null || !self.input.read(cx).value().is_empty();
        match (self.secret, self.used, has_value) {
            (true, ..) => t!("run-config-value-secret"),
            (_, false, _) => t!("run-config-value-unused"),
            (.., true) => t!("run-config-value-saved"),
            (.., false) => t!("run-config-value-asked"),
        }
    }
}

/// One configuration as it is being edited.
pub(crate) struct Form {
    /// As its file holds it; `None` for one not saved yet.
    before: Option<(Place, RunConfig)>,
    /// As the form was first filled in, to know what was changed.
    opened: Option<(Place, RunConfig)>,
    id: Uuid,
    workspace: Option<Uuid>,
    pub name: Entity<InputState>,
    /// The place is the row: only offered while a workspace is open.
    pub place: Option<Choice>,
    /// A file as its whole path, wherever it is.
    pub script: Script,
    /// The text `script` gets when this is saved. Its path follows the name and the place.
    copy: Option<ScriptCopy>,
    /// What the path was chosen for.
    planned: Option<(String, Place)>,
    /// While there is no script to run: the tab in front, whose script can be used.
    offer: Option<(String, TabScript)>,
    sources: Vec<Source>,
    pub source: Choice,
    pub database: Entity<InputState>,
    pub schema: Entity<InputState>,
    pub transactions: Choice,
    pub stop_on_error: bool,
    pub values: Vec<ValueRow>,
    /// Why the script's parameters are not known.
    unread: Option<String>,
    _subs: Vec<Subscription>,
}

pub struct RunConfigDialog {
    main: Entity<MainWindow>,
    configs: Entity<RunConfigs>,
    pub(crate) form: Form,
    /// Why the last attempt to write failed.
    error: Option<String>,
    _read: Option<Task<()>>,
    _browse: Option<Task<()>>,
}

const WIDTH: f32 = 880.;
const LIST_WIDTH: f32 = 220.;
const LABEL_WIDTH: f32 = 130.;
const HEIGHT: f32 = 460.;

/// `base`, or with a number the first that is not in `taken`.
fn free_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{base} {n}");
        n += 1;
    }
    name
}

fn workspace_root(cx: &App) -> Option<PathBuf> {
    workspace_state::current(cx).map(|w| w.read(cx).open.root.clone())
}

/// The data sources a script can run on: not the folders of DDL files.
fn sources(configs: &Entity<RunConfigs>, cx: &App) -> Vec<Source> {
    let mut all = Vec::new();
    if let Some(workspace) = workspace_state::current(cx) {
        let w = workspace.read(cx);
        for (id, _) in w.choices() {
            if let Some(p) = w.source_in_file(id).filter(|p| p.ddl.is_none()) {
                all.push(Source {
                    of: SourceRef::Workspace(id),
                    name: source_name(p),
                    engine: Some(p.engine),
                });
            }
        }
    }
    for p in configs.read(cx).own().iter().filter(|p| p.ddl.is_none()) {
        all.push(Source {
            of: SourceRef::Computer(p.id),
            name: source_name(p),
            engine: Some(p.engine),
        });
    }
    all
}

/// As wide as its row: a button puts what is narrower in the middle.
fn name_in_list(ix: String, name: String) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .debug_selector(move || format!("run-config-name-{ix}"))
        .truncate()
        .child(name)
}

fn text_of(input: &Entity<InputState>, cx: &App) -> Option<String> {
    let text = input.read(cx).value().trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn row_of(choice: &Choice, cx: &App) -> usize {
    choice.read(cx).selected_index(cx).map_or(0, |ix| ix.row)
}

impl Form {
    fn new(
        before: Option<(Place, RunConfig)>,
        place: Place,
        config: RunConfig,
        configs: &Entity<RunConfigs>,
        window: &mut Window,
        cx: &mut Context<RunConfigDialog>,
    ) -> Self {
        let root = workspace_root(cx);
        let script = match (&config.script, &root) {
            (Script::Inside(rel), Some(root)) => Script::File(root.join(rel.as_str())),
            (script, _) => script.clone(),
        };
        let mut sources = sources(configs, cx);
        let row = sources.iter().position(|s| s.of == config.source);
        let row = row.unwrap_or_else(|| {
            sources.push(Source {
                of: config.source,
                name: t!("run-config-unknown-source"),
                engine: None,
            });
            sources.len() - 1
        });
        let mut subs = Vec::new();
        let mut choice = |names: Vec<String>, row: usize, cx: &mut Context<RunConfigDialog>| {
            let c = cx.new(|cx| SelectState::new(names, Some(IndexPath::new(row)), window, cx));
            subs.push(cx.subscribe_in(
                &c,
                window,
                |this, _, _: &SelectEvent<Vec<String>>, window, cx| {
                    this.plan(cx);
                    // Another data source may write its parameters in another way.
                    this.read_script(window, cx);
                    cx.notify();
                },
            ));
            c
        };
        let place = root.is_some().then(|| {
            let names = vec![t!("run-config-here"), t!("run-config-computer")];
            choice(names, usize::from(place == Place::Computer), cx)
        });
        let names = sources.iter().map(|s| s.name.clone()).collect();
        let source = choice(names, row, cx);
        let modes = std::iter::once(t!("run-config-as-connection"));
        let modes = modes.chain(TxMode::ALL.map(|m| m.label().to_string()));
        let mode = config
            .transactions
            .and_then(|m| TxMode::ALL.iter().position(|o| *o == m));
        let transactions = choice(modes.collect(), mode.map_or(0, |ix| ix + 1), cx);
        let mut input = |text: String, cx: &mut Context<RunConfigDialog>| {
            let i = cx.new(|cx| InputState::new(window, cx).default_value(text));
            subs.push(cx.subscribe(&i, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
            i
        };
        let name = input(config.name.clone(), cx);
        let database = input(config.database.clone().unwrap_or_default(), cx);
        let schema = input(config.schema.clone().unwrap_or_default(), cx);
        let values = config
            .values
            .iter()
            .map(|(name, value)| ValueRow {
                name: name.clone(),
                kind: ParamKind::Bound,
                secret: false,
                null: value.is_none(),
                used: true,
                input: input(value.clone().unwrap_or_default(), cx),
            })
            .collect();
        subs.push(cx.observe(&name, |this, _, cx| this.plan(cx)));
        Self {
            before,
            opened: None,
            id: config.id,
            workspace: config.workspace,
            name,
            place,
            script,
            copy: None,
            planned: None,
            offer: None,
            sources,
            source,
            database,
            schema,
            transactions,
            stop_on_error: config.stop_on_error,
            values,
            unread: None,
            _subs: subs,
        }
    }

    fn source(&self, cx: &App) -> Option<&Source> {
        self.sources.get(row_of(&self.source, cx))
    }

    fn engine(&self, cx: &App) -> Option<EngineKind> {
        self.source(cx)?.engine
    }

    fn has_schemas(&self, cx: &App) -> bool {
        let has = |e| dialect_for(e).choose_schema_sql("schema").is_some();
        self.engine(cx).is_none_or(has)
    }

    fn saved_in(&self, cx: &App) -> Place {
        match &self.place {
            Some(choice) if row_of(choice, cx) == 0 => Place::Workspace,
            _ => Place::Computer,
        }
    }

    /// What Save would write, and where.
    pub(crate) fn now(&self, cx: &App) -> Option<(Place, RunConfig)> {
        let place = self.saved_in(cx);
        let script = match (&self.script, place, workspace_root(cx)) {
            (Script::File(path), Place::Workspace, Some(root)) => {
                inside(path, &root).map_or_else(|| self.script.clone(), Script::Inside)
            }
            _ => self.script.clone(),
        };
        let mode = row_of(&self.transactions, cx).checked_sub(1);
        let values: BTreeMap<String, Option<String>> = self
            .values
            .iter()
            .filter(|v| !v.secret)
            .filter_map(|v| {
                let text = v.input.read(cx).value().to_string();
                match (v.null, text.is_empty()) {
                    (true, _) => Some((v.name.clone(), None)),
                    (false, false) => Some((v.name.clone(), Some(text))),
                    (false, true) => None,
                }
            })
            .collect();
        let config = RunConfig {
            id: self.id,
            name: text_of(&self.name, cx).unwrap_or_default(),
            script,
            source: self.source(cx)?.of,
            workspace: self.workspace,
            database: text_of(&self.database, cx),
            // Not shown, so not kept either: it would refuse the run.
            schema: text_of(&self.schema, cx).filter(|_| self.has_schemas(cx)),
            transactions: mode.and_then(|ix| TxMode::ALL.get(ix).copied()),
            stop_on_error: self.stop_on_error,
            values,
        };
        Some((place, config))
    }
}

impl RunConfigDialog {
    fn new(
        main: Entity<MainWindow>,
        start: Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let configs = main.read(cx).run_configs.clone();
        configs.update(cx, |c, cx| c.refresh(cx));
        let entry = {
            let all = configs.read(cx);
            match &start {
                Start::Edit(place, id) => all.find(*place, *id),
                Start::List => all.last().or(all.listed().first()),
                Start::New(..) => None,
            }
            .cloned()
        };
        let form = match (entry, start) {
            (Some(l), _) => Self::form_of(&l, &configs, window, cx),
            (None, Start::New(config, copy)) => Form {
                copy,
                ..Self::new_form(*config, &configs, window, cx)
            },
            (None, _) => {
                let blank = Self::blank(&main, cx);
                Self::new_form(blank, &configs, window, cx)
            }
        };
        let mut this = Self {
            main,
            configs,
            form,
            error: None,
            _read: None,
            _browse: None,
        };
        this.opened(window, cx);
        this
    }

    fn form_of(
        l: &Listed,
        configs: &Entity<RunConfigs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let before = Some((l.place, l.config.clone()));
        Form::new(before, l.place, l.config.clone(), configs, window, cx)
    }

    /// One that is not in a file yet: with a name of its own, in the workspace if it fits there.
    fn new_form(
        mut config: RunConfig,
        configs: &Entity<RunConfigs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Form {
        let in_workspace = match (&config.script, workspace_root(cx)) {
            (Script::File(path), Some(root)) => inside(path, &root).is_some(),
            (script, _) => matches!(script, Script::Inside(_)),
        } && matches!(config.source, SourceRef::Workspace(_));
        let place = match in_workspace {
            true => Place::Workspace,
            false => Place::Computer,
        };
        if !config.name.is_empty() {
            config.name = free_name(&config.name, &names(configs, cx));
        }
        Form::new(None, place, config, configs, window, cx)
    }

    fn blank(main: &Entity<MainWindow>, cx: &App) -> RunConfig {
        let here = source_ref(main.read(cx).conns.read(cx).profile.id, cx);
        let all = sources(&main.read(cx).run_configs, cx);
        // The window may be on a folder of DDL files, where nothing runs.
        let listed = all.iter().any(|s| s.of == here);
        let source = all.first().filter(|_| !listed).map_or(here, |s| s.of);
        RunConfig {
            id: Uuid::new_v4(),
            name: String::new(),
            script: Script::Gone,
            source,
            workspace: None,
            database: None,
            schema: None,
            transactions: None,
            stop_on_error: true,
            values: BTreeMap::new(),
        }
    }

    /// Another form is there: what it says now is unchanged.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.plan(cx);
        self.form.opened = self.form.now(cx);
        self.read_script(window, cx);
        cx.notify();
    }

    pub(crate) fn is_changed(&self, cx: &App) -> bool {
        self.form.now(cx) != self.form.opened
    }

    /// Why it cannot be kept as it is.
    pub(crate) fn unfit(&self, cx: &App) -> Option<Unfit> {
        let (place, config) = self.form.now(cx)?;
        let all = self.configs.read(cx).listed().iter();
        let others: Vec<RunConfig> = all
            .filter(|l| l.place == place)
            .map(|l| l.config.clone())
            .collect();
        config.check(place, &others).err()
    }

    /// The data source the file is set to, when it is another one: the run would refuse.
    pub(crate) fn set_elsewhere(&self, cx: &App) -> Option<String> {
        let Script::File(path) = &self.form.script else {
            return None;
        };
        let workspace = workspace_state::current(cx)?;
        let workspace = workspace.read(cx);
        let set = workspace.mapping_for(path).source?;
        if self.form.source(cx)?.of == SourceRef::Workspace(set) {
            return None;
        }
        Some(
            workspace
                .source_in_file(set)
                .map_or_else(|| t!("run-config-unknown-source"), source_name),
        )
    }

    #[cfg(test)]
    pub fn source_names_for_test(&self) -> Vec<String> {
        self.form.sources.iter().map(|s| s.name.clone()).collect()
    }

    // ---- the script and its parameters -------------------------------------------------------

    /// Where a copied script of this name can go, the best first: to no file that is there, and to
    /// none that an open tab or another configuration takes for its own.
    fn free_paths<'a>(
        &'a self,
        name: &str,
        place: Place,
        cx: &'a App,
    ) -> impl Iterator<Item = PathBuf> + use<'a> {
        let dir = match (place, workspace_root(cx)) {
            (Place::Workspace, Some(root)) => root,
            _ => saveslot_store::scratch_dir(&cx.global::<AppState>().store.config_dir),
        };
        let paths = script_file_names(name).map(move |file| dir.join(file));
        paths.filter(|path| {
            let others = self.configs.read(cx).listed().iter();
            let mut others = others.filter(|l| l.config.id != self.form.id);
            path.symlink_metadata().is_err()
                && self.main.read(cx).script_tab(path, cx).is_none()
                && !others.any(|l| l.path.as_ref() == Some(path))
        })
    }

    /// Choose the file of a copied script, once the name or the place is another one.
    fn plan(&mut self, cx: &mut Context<Self>) {
        if self.form.copy.is_none() {
            return;
        }
        let name = text_of(&self.form.name, cx).unwrap_or_default();
        let place = self.form.saved_in(cx);
        let wanted = Some((name, place));
        if self.form.planned == wanted {
            return;
        }
        let name = wanted.as_ref().map_or("", |(name, _)| name);
        let path = self.free_paths(name, place, cx).next();
        self.form.script = path.map_or(Script::Gone, Script::File);
        self.form.planned = wanted;
        cx.notify();
    }

    /// Write a copied script to its file, which is given back.
    fn write_copy(&self, cx: &App) -> Result<Option<PathBuf>, String> {
        let Some(copy) = &self.form.copy else {
            return Ok(None);
        };
        let name = text_of(&self.form.name, cx).unwrap_or_default();
        for path in self.free_paths(&name, self.form.saved_in(cx), cx) {
            match saveslot_store::create_text(&path, &copy.text) {
                Ok(()) => return Ok(Some(path)),
                // Somebody was faster: the next one.
                Err(FileError::Exists) => {}
                Err(e) => return Err(format!("{}: {e}", shown_path(&path, cx))),
            }
        }
        Ok(None)
    }

    /// Run what a tab holds: its file, or a copy of its text.
    pub(crate) fn use_script(
        &mut self,
        script: TabScript,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match script {
            TabScript::File(path) => self.set_file(&path, window, cx),
            TabScript::Copy(copy) => {
                self.name_after(&copy.from, window, cx);
                self.form.copy = Some(copy);
                self.form.planned = None;
                self.plan(cx);
                self.read_script(window, cx);
            }
        }
    }

    /// Find the script's parameters: in what will be copied or its open tab, else in the file.
    fn read_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._read = None;
        let missing = match &self.form.script {
            Script::File(path) => self.form.copy.is_none() && !path.is_file(),
            Script::Inside(_) | Script::Gone => true,
        };
        let source = self.form.source(cx).filter(|_| missing).map(|s| s.of);
        self.form.offer = source.and_then(|of| self.main.read(cx).script_in_front(of, cx));
        if let Some(copy) = &self.form.copy {
            let text = copy.text.clone();
            return self.found(Ok(text), window, cx);
        }
        let Script::File(path) = self.form.script.clone() else {
            return self.found(Ok(String::new()), window, cx);
        };
        if let Some(q) = self.main.read(cx).script_tab(&path, cx) {
            let text = q.read(cx).text(cx);
            return self.found(Ok(text), window, cx);
        }
        self._read = Some(cx.spawn_in(window, async move |this, cx| {
            let read = {
                let path = path.clone();
                cx.background_spawn(async move { saveslot_store::read_text(&path) })
                    .await
            };
            let read = match read {
                Ok(file) => Ok(file.text),
                Err(e) => Err(e.to_string()),
            };
            this.update_in(cx, |this, window, cx| this.found(read, window, cx))
                .ok();
        }));
    }

    fn found(&mut self, text: Result<String, String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = match text {
            Ok(text) => text,
            Err(why) => {
                self.form.unread = Some(why);
                return cx.notify();
            }
        };
        self.form.unread = None;
        let dialect = self.form.engine(cx);
        let dialect = dialect.map_or(SqlDialect::Postgres, saveslot_lang::sql_dialect);
        let patterns = patterns_for(dialect, &cx.global::<AppState>().settings.user.parameters);
        let mut old = std::mem::take(&mut self.form.values);
        let mut rows: Vec<ValueRow> = Vec::new();
        for (sql, _) in statements_in(&text, 0, dialect) {
            for p in find_params(&sql, dialect, patterns) {
                if rows.iter().any(|r| r.name == p.name) {
                    continue;
                }
                let known = old.iter().position(|o| o.name == p.name);
                let input = match known.map(|ix| old.remove(ix)) {
                    Some(o) => (o.input, o.null),
                    None => (self.value_input(window, cx), false),
                };
                rows.push(ValueRow {
                    secret: is_secret_parameter(&p.name),
                    name: p.name,
                    kind: p.kind,
                    used: true,
                    input: input.0,
                    null: input.1,
                });
            }
        }
        // A value nobody asks for any more: shown until it is removed. An empty one is nothing.
        old.retain(|o| o.null || !o.input.read(cx).value().is_empty());
        rows.extend(old.into_iter().map(|o| ValueRow { used: false, ..o }));
        self.form.values = rows;
        cx.notify();
    }

    fn value_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        self.form._subs.push(sub);
        input
    }

    pub(crate) fn remove_value(&mut self, name: &str, cx: &mut Context<Self>) {
        self.form.values.retain(|v| v.used || v.name != name);
        cx.notify();
    }

    pub(crate) fn set_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.form.copy = None;
        self.form.script = Script::File(path.to_path_buf());
        if let Some(stem) = path.file_stem() {
            self.name_after(&stem.to_string_lossy(), window, cx);
        }
        self.read_script(window, cx);
        cx.notify();
    }

    /// Give one without a name the name of its script.
    fn name_after(&mut self, script: &str, window: &mut Window, cx: &mut Context<Self>) {
        if text_of(&self.form.name, cx).is_none() {
            let name = free_name(script, &names(&self.configs, cx));
            self.form
                .name
                .update(cx, |i, cx| i.set_value(name, window, cx));
        }
    }

    pub(crate) fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self._browse = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };
            // As the workspace's folder is kept: a link in the way must not make it look outside.
            let path = cx
                .background_spawn(async move { std::fs::canonicalize(&path).unwrap_or(path) })
                .await;
            this.update_in(cx, |this, window, cx| this.set_file(&path, window, cx))
                .ok();
        }));
    }

    // ---- the list ----------------------------------------------------------------------------

    /// Show another one, asking first when this one was changed.
    pub(crate) fn go_to(&mut self, to: Start, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_changed(cx) {
            let me = cx.entity();
            return ask_to_discard(window, cx, move |window, cx| {
                me.update(cx, |d, cx| d.show(to.clone(), window, cx));
            });
        }
        self.show(to, window, cx);
    }

    fn show(&mut self, to: Start, window: &mut Window, cx: &mut Context<Self>) {
        let main = self.main.clone();
        *self = Self::new(main, to, window, cx);
        // The field that had the focus is gone, and without it no key would arrive. Once a
        // question that is still open has given the focus back.
        let name = self.form.name.clone();
        window.defer(cx, move |window, cx| {
            name.update(cx, |i, cx| i.focus(window, cx))
        });
    }

    pub(crate) fn new_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank = Self::blank(&self.main, cx);
        self.go_to(Start::New(Box::new(blank), None), window, cx);
    }

    /// A copy of what is shown, with a name and an id of its own.
    pub(crate) fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, mut copy)) = self.form.now(cx) else {
            return;
        };
        copy.id = Uuid::new_v4();
        copy.name = t!("run-config-copy", name = copy.name);
        copy.script = self.form.script.clone();
        let script = self.form.copy.clone();
        self.go_to(Start::New(Box::new(copy), script), window, cx);
    }

    pub(crate) fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((place, config)) = self.form.before.clone() else {
            return;
        };
        let me = cx.entity();
        let title = t!("run-config-delete-title", name = config.name);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title(title.clone())
                .description(t!("run-config-delete-body"))
                .ok_text(t!("run-config-delete"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    me.update(cx, |d, cx| {
                        let configs = d.configs.clone();
                        match configs.update(cx, |c, cx| c.delete(place, config.id, cx)) {
                            Ok(()) => d.show(Start::List, window, cx),
                            Err(why) => d.failed(why, cx),
                        }
                    });
                    true
                })
        });
    }

    // ---- saving and closing ------------------------------------------------------------------

    fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(t!("run-config-not-saved", why = why));
        cx.notify();
    }

    /// Writes it and closes; with `run`, runs it then.
    pub(crate) fn save(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.unfit(cx).is_some() {
            return;
        }
        // First the script, so that no configuration is ever saved without one.
        let written = match self.write_copy(cx) {
            Ok(written) => written,
            Err(why) => return self.failed(why, cx),
        };
        if let Some(path) = &written {
            self.form.script = Script::File(path.clone());
        }
        let Some(now) = self.form.now(cx) else {
            return;
        };
        let (place, id) = (now.0, now.1.id);
        let before = self.form.before.clone();
        let configs = self.configs.clone();
        let saved = configs.update(cx, |c, cx| c.save(before, now, cx));
        if let (Err(_), Some(path)) = (&saved, &written) {
            // Best effort: it is a copy, and the text is still here for the next attempt.
            let _ = std::fs::remove_file(path);
        }
        match saved {
            Ok(()) => {
                if written.is_some() {
                    let files = self.main.read(cx).files.clone();
                    files.update(cx, |f, cx| f.reload(cx));
                }
                window.close_dialog(cx);
                let saved = configs.read(cx).find(place, id).cloned();
                if let Some(saved) = saved.filter(|_| run) {
                    let main = self.main.clone();
                    window.defer(cx, move |window, cx| {
                        main.update(cx, |w, cx| w.run_configuration(&saved, window, cx))
                    });
                }
            }
            Err(SaveError::Changed) => self.ask_to_replace(run, window, cx),
            Err(SaveError::Unfit(why)) => self.failed(why.to_string(), cx),
            Err(SaveError::Failed(why)) => self.failed(why, cx),
        }
    }

    fn ask_to_replace(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title(t!("run-config-replace-title"))
                .description(t!("run-config-replace-body"))
                .ok_text(t!("run-config-replace"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let me = me.clone();
                    // Once this question is gone, which would be closed in the dialog's place.
                    window.defer(cx, move |window, cx| {
                        me.update(cx, |d, cx| {
                            // What was just listed is what is replaced, and nothing newer.
                            d.form.before = d.form.before.take().and_then(|(place, old)| {
                                let all = d.configs.read(cx);
                                Some((place, all.find(place, old.id)?.config.clone()))
                            });
                            d.save(run, window, cx);
                        })
                    });
                    true
                })
        });
    }

    /// Whether the dialog may close now; asks when something was changed.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_changed(cx) {
            return true;
        }
        // The question and this dialog beneath it.
        ask_to_discard(window, cx, |window, cx| window.close_all_dialogs(cx));
        false
    }

    // ---- drawing -----------------------------------------------------------------------------

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.form.before.as_ref().map(|(place, c)| (*place, c.id));
        let mut list = v_flex().id("run-configs").gap(px(2.)).flex_1();
        let mut last = None;
        for (ix, l) in self.configs.read(cx).listed().iter().enumerate() {
            if last != Some(l.place) {
                last = Some(l.place);
                let heading = match l.place {
                    Place::Workspace => t!("run-config-here"),
                    Place::Computer => t!("run-config-computer"),
                };
                list = list.child(ui::caption(heading, cx));
            }
            let at = (l.place, l.config.id);
            let mut button = Button::new(("run-config", ix))
                .debug_selector(move || format!("run-config-{ix}"))
                .ghost()
                .small()
                .w_full()
                .selected(shown == Some(at))
                .accessibility_label(l.config.name.clone())
                .child(name_in_list(ix.to_string(), l.config.name.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go_to(Start::Edit(at.0, at.1), window, cx)
                }));
            if let Some(why) = &l.problem {
                button = button.icon(IconName::TriangleAlert).tooltip(why.clone());
            }
            list = list.child(button);
        }
        if self.form.before.is_none() {
            let new = Button::new("run-config-unsaved").ghost().small().w_full();
            list = list.child(
                new.selected(true)
                    .accessibility_label(t!("run-config-new"))
                    .child(name_in_list("new".to_owned(), t!("run-config-new"))),
            );
        }
        v_flex()
            .key_context(CTX_SETTINGS)
            .w(px(LIST_WIDTH))
            .flex_shrink_0()
            .gap(ui::space::SM)
            .child(list.overflow_y_scroll())
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        ui::icon_button("run-config-add", IconName::Plus, t!("run-config-new"))
                            .on_click(cx.listener(|this, _, w, cx| this.new_one(w, cx))),
                    )
                    .child(
                        ui::icon_button(
                            "run-config-duplicate",
                            IconName::Copy,
                            t!("run-config-duplicate"),
                        )
                        .debug_selector(|| "run-config-duplicate".into())
                        .on_click(cx.listener(|this, _, w, cx| this.duplicate(w, cx))),
                    )
                    .child(
                        ui::icon_button(
                            "run-config-remove",
                            IconName::Trash,
                            t!("run-config-delete"),
                        )
                        .disabled(self.form.before.is_none())
                        .debug_selector(|| "run-config-remove".into())
                        .on_click(cx.listener(|this, _, w, cx| this.ask_to_delete(w, cx))),
                    ),
            )
    }

    fn script_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown = match &self.form.script {
            Script::File(path) => {
                let root = workspace_root(cx);
                let inside = root.and_then(|root| inside(path, &root));
                inside.map_or_else(|| shown_path(path, cx), |rel| rel.as_str().into())
            }
            Script::Inside(_) | Script::Gone => t!("run-config-nothing-chosen"),
        };
        let name = ui::named_label(shown).truncate();
        let mut row = h_flex()
            .key_context(CTX_SETTINGS)
            .gap(ui::space::SM)
            .child(div().flex_1().min_w_0().child(name));
        if let Some((title, script)) = self.form.offer.clone() {
            row = row.child(
                Button::new("run-config-use-tab")
                    .debug_selector(|| "run-config-use-tab".into())
                    .small()
                    .label(use_tab_label(&title))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.use_script(script.clone(), w, cx)),
                    ),
            );
        }
        row.child(
            Button::new("run-config-browse")
                .small()
                .label(t!("run-config-choose-file"))
                .on_click(cx.listener(|this, _, w, cx| this.browse(w, cx))),
        )
        .into_any_element()
    }

    fn value_row(&self, ix: usize, v: &ValueRow, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let row = h_flex().id(("run-config-value", ix)).gap(ui::space::SM);
        let row = row.child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_shrink_0()
                .truncate()
                .child(v.name.clone()),
        );
        if v.secret {
            let note = Label::new(v.said(cx));
            return row.child(note.text_color(muted)).into_any_element();
        }
        let what = v.said(cx);
        let mut row = row.child(
            div().flex_1().child(
                Input::new(&v.input)
                    .aria_label(v.name.clone())
                    .small()
                    .disabled(v.null || !v.used),
            ),
        );
        // Pasted text has no NULL.
        if v.kind == ParamKind::Bound && v.used {
            row = row.child(
                Checkbox::new(("run-config-null", ix))
                    .debug_selector(move || format!("run-config-null-{ix}"))
                    .label("NULL")
                    .checked(v.null)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        if let Some(v) = this.form.values.get_mut(ix) {
                            v.null = *on;
                        }
                        cx.notify();
                    })),
            );
        }
        row = row.child(
            div()
                .w(px(110.))
                .child(Label::new(what).text_size(ui::text::SM).text_color(muted)),
        );
        if !v.used {
            let name = v.name.clone();
            let remove = ui::icon_button(
                ("run-config-forget", ix),
                IconName::X,
                t!("run-config-value-remove"),
            )
            .debug_selector(move || format!("run-config-forget-{ix}"))
            .on_click(cx.listener(move |this, _, _, cx| this.remove_value(&name, cx)));
            row = row.child(div().key_context(CTX_SETTINGS).child(remove));
        }
        row.into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let danger = cx.theme().danger;
        let ready = self.unfit(cx).is_none();
        let error = self.error.clone();
        h_flex()
            .key_context(CTX_SETTINGS)
            .w_full()
            .gap(ui::space::SM)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .children(error.map(|e| Label::new(e).text_color(danger))),
            )
            .child(
                Button::new("run-config-cancel")
                    .debug_selector(|| "run-config-cancel".into())
                    .small()
                    .label(t!("run-config-cancel"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.may_close(window, cx) {
                            window.close_dialog(cx);
                        }
                    })),
            )
            .child(
                Button::new("run-config-save")
                    .debug_selector(|| "run-config-save".into())
                    .small()
                    .label(t!("run-config-save"))
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, w, cx| this.save(false, w, cx))),
            )
            .child(
                Button::new("run-config-save-run")
                    .debug_selector(|| "run-config-save-run".into())
                    .small()
                    .primary()
                    .label(t!("run-config-save-run"))
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, w, cx| this.save(true, w, cx))),
            )
    }
}

/// Beside other buttons, so a long file name is cut.
pub(crate) fn use_tab_label(title: &str) -> String {
    const MAX: usize = 28;
    let mut name: String = title.chars().take(MAX).collect();
    if name.len() < title.len() {
        name.push('…');
    }
    t!("run-config-use-tab", name = name)
}

fn names(configs: &Entity<RunConfigs>, cx: &App) -> Vec<String> {
    let all = configs.read(cx).listed().iter();
    all.map(|l| l.config.name.trim().to_string()).collect()
}

fn ask_to_discard(
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(&mut Window, &mut App) + Clone + 'static,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        alert
            .title(t!("run-config-discard-title"))
            .description(t!("run-config-discard-body"))
            .ok_text(t!("run-config-discard"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t!("run-config-keep-editing"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                then(window, cx);
                true
            })
    });
}

fn field(label: String, control: AnyElement) -> Div {
    h_flex()
        .gap(ui::space::SM)
        .child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_shrink_0()
                .child(ui::named_label(label)),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A line under a field, in line with the controls.
fn below(text: String, color: gpui_kit::Hsla) -> Div {
    div().pl(px(LABEL_WIDTH + 8.)).child(
        ui::named_label(text)
            .text_size(ui::text::SM)
            .text_color(color),
    )
}

impl Render for RunConfigDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, warning, border) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.warning, theme.border)
        };
        let form = &self.form;
        let unfit = self.unfit(cx);
        // Each reason goes below the field that is wrong.
        let wrong = |at: fn(&Unfit) -> bool| {
            unfit.as_ref().filter(|why| at(why)).map(|why| {
                below(why.to_string(), warning).debug_selector(|| "run-config-unfit".into())
            })
        };
        let mut page = v_flex()
            .id("run-config-page")
            .flex_1()
            .min_w_0()
            .gap(ui::space::SM)
            .overflow_y_scroll();
        page = page.child(field(
            t!("run-config-name"),
            Input::new(&form.name)
                .aria_label(t!("run-config-name"))
                .small()
                .into_any_element(),
        ));
        page = page.children(wrong(|w| matches!(w, Unfit::NoName | Unfit::NameTaken)));
        let place = match &form.place {
            Some(place) => Select::new(place)
                .accessibility_label(t!("run-config-save-in"))
                .small()
                .into_any_element(),
            None => Label::new(t!("run-config-computer")).into_any_element(),
        };
        page = page.child(field(t!("run-config-save-in"), place));
        page = page.children(wrong(|w| {
            matches!(w, Unfit::ScriptOutside | Unfit::SourceNotShared)
        }));
        page = page.child(field(t!("run-config-runs"), self.script_row(cx)));
        page = page.children(wrong(|w| matches!(w, Unfit::NoScript)));
        if let Some(copy) = &form.copy {
            let text = t!("run-config-copy-of", name = copy.from.clone());
            page = page.child(below(text, muted));
        }
        page = page.child(field(
            t!("run-config-source"),
            Select::new(&form.source)
                .accessibility_label(t!("run-config-source"))
                .small()
                .into_any_element(),
        ));
        if let Some(source) = self.set_elsewhere(cx) {
            let text = t!("run-config-set-elsewhere", source = source);
            page = page.child(below(text, warning));
        }
        page = page.child(field(
            t!("run-config-database"),
            Input::new(&form.database)
                .aria_label(t!("run-config-database"))
                .small()
                .into_any_element(),
        ));
        if form.has_schemas(cx) {
            page = page.child(field(
                t!("run-config-schema"),
                Input::new(&form.schema)
                    .aria_label(t!("run-config-schema"))
                    .small()
                    .into_any_element(),
            ));
        }
        page = page.child(below(t!("run-config-empty-means"), muted));
        page = page.child(field(
            t!("run-config-transactions"),
            Select::new(&form.transactions)
                .accessibility_label(t!("run-config-transactions"))
                .small()
                .into_any_element(),
        ));
        page = page.child(field(
            String::new(),
            Checkbox::new("run-config-stop")
                .label(t!("run-config-stop"))
                .checked(form.stop_on_error)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    this.form.stop_on_error = *on;
                    cx.notify();
                }))
                .into_any_element(),
        ));
        if !form.values.is_empty() || form.unread.is_some() {
            let title = ui::named_label(t!("run-config-parameters"));
            page = page.child(div().pt(ui::space::SM).child(title.font_semibold()));
        }
        if let Some(why) = &form.unread {
            page = page.child(ui::named_label(why.clone()).text_color(warning));
        }
        for (ix, v) in form.values.iter().enumerate() {
            page = page.child(self.value_row(ix, v, cx));
            if matches!(&unfit, Some(Unfit::SecretValue(name)) if *name == v.name) {
                page = page.children(wrong(|w| matches!(w, Unfit::SecretValue(_))));
            }
        }
        h_flex()
            .items_start()
            .h(px(HEIGHT))
            .gap(ui::space::MD)
            .child(
                self.list(cx)
                    .h_full()
                    .pr(ui::space::SM)
                    .border_r_1()
                    .border_color(border),
            )
            .child(page.h_full())
    }
}

/// Open the dialog. Not from within an update of `main`, which it reads.
pub fn open(
    main: Entity<MainWindow>,
    start: Start,
    window: &mut Window,
    cx: &mut App,
) -> Entity<RunConfigDialog> {
    let view = cx.new(|cx| RunConfigDialog::new(main, start, window, cx));
    let shown = view.clone();
    window.open_dialog(cx, move |d, _, cx| {
        let (on_ok, on_cancel) = (shown.clone(), shown.clone());
        let footer = shown.update(cx, |d, cx| d.footer(cx));
        d.title(t!("run-config-title"))
            .width(px(WIDTH))
            .on_ok(move |_, window, cx| {
                // It closes itself, once it is written.
                on_ok.update(cx, |d, cx| d.save(false, window, cx));
                false
            })
            .on_cancel(move |_, window, cx| on_cancel.update(cx, |d, cx| d.may_close(window, cx)))
            .child(shown.clone())
            .footer(footer)
    });
    #[cfg(test)]
    cx.set_global(OpenedForTest(view.clone()));
    let name = view.read(cx).form.name.clone();
    name.update(cx, |i, cx| i.focus(window, cx));
    view
}

/// The dialog opened last, for one a command opened.
#[cfg(test)]
pub struct OpenedForTest(pub Entity<RunConfigDialog>);

#[cfg(test)]
impl gpui_kit::Global for OpenedForTest {}
