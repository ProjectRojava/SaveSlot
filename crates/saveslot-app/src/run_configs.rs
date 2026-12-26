//! The run configurations as they are listed (ADR-101): both files read together, what is wrong
//! with each entry, the one used last, and what happens to them when a script moves.
//!
//! Every change is made on the file as it is then, never on this list, which may be older.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Context};
use saveslot_core::run_config::{Place, RunConfig, RunConfigDoc, Script, SourceRef, Unfit};
use saveslot_core::workspace::RelPath;
use saveslot_core::{ConnectionProfile, EnvTag};
use saveslot_store::LoadedRunConfigs;
use uuid::Uuid;

use crate::i18n::t;
use crate::query_tab::leads_out;
use crate::state::AppState;
use crate::theme::env_label;
use crate::workspace_state;

#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub config: RunConfig,
    pub place: Place,
    /// The connection as the app knows it, when there is one.
    pub profile: Option<ConnectionProfile>,
    /// Where the script is, for a file.
    pub path: Option<PathBuf>,
    /// Why it cannot run.
    pub problem: Option<String>,
}

impl Listed {
    /// The name of its data source, with the environment that tells two of one name apart.
    pub fn source_name(&self) -> String {
        self.profile.as_ref().map(source_name).unwrap_or_default()
    }

    /// What stands beside its name in a list: why it cannot run, or where it runs.
    pub fn detail(&self) -> String {
        self.problem.clone().unwrap_or_else(|| self.source_name())
    }
}

pub(crate) fn source_name(profile: &ConnectionProfile) -> String {
    match profile.color {
        EnvTag::None | EnvTag::Custom(_) => profile.name.clone(),
        tag => format!("{} ({})", profile.name, env_label(tag)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The entry is not the one that was looked at any more; nothing was written.
    Changed,
    Unfit(Unfit),
    Failed(String),
}

pub struct RunConfigs {
    listed: Vec<Listed>,
    /// What is wrong with each file, to be shown.
    notes: Vec<(Place, String)>,
    last: Option<(Place, Uuid)>,
    /// Those whose console went while their file could not be written: its number may be used
    /// again, and they must not run what is there then.
    lost: HashSet<Uuid>,
}

/// Where `path` is once `from` became `to`; `None` when it is not in `from`.
pub(crate) fn moved(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

fn load(place: Place, cx: &App) -> LoadedRunConfigs {
    match place {
        Place::Computer => cx.global::<AppState>().store.load_run_configs(),
        Place::Workspace => workspace_state::current(cx)
            .map(|w| w.read(cx).open.load_run_configs())
            .unwrap_or_default(),
    }
}

fn change(place: Place, cx: &App, change: impl FnOnce(&mut RunConfigDoc)) -> Result<(), String> {
    match place {
        Place::Computer => cx
            .global::<AppState>()
            .store
            .change_run_configs(change)
            .map_err(|e| e.to_string()),
        Place::Workspace => workspace_state::current(cx)
            .ok_or_else(|| t!("run-config-no-workspace"))?
            .read(cx)
            .open
            .change_run_configs(change)
            .map_err(|e| e.to_string()),
    }
}

fn last_key(cx: &App) -> String {
    match workspace_state::current(cx) {
        Some(w) => format!("run-configuration:{}", w.read(cx).open.doc.id()),
        None => "run-configuration:none".into(),
    }
}

impl RunConfigs {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            listed: Vec::new(),
            notes: Vec::new(),
            last: None,
            lost: HashSet::new(),
        };
        this.refresh(cx);
        this
    }

    /// Reads both files again. Not to be called while drawing.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let own = cx.global::<AppState>().store.load_connections().profiles;
        let open = workspace_state::current(cx).map(|w| w.read(cx).open.doc.id());
        self.listed.clear();
        self.notes.clear();
        for place in [Place::Workspace, Place::Computer] {
            let loaded = load(place, cx);
            self.notes
                .extend(loaded.notes.into_iter().map(|n| (place, n)));
            for mut config in loaded.configs {
                if config.workspace.is_some() && config.workspace != open {
                    continue;
                }
                if self.lost.contains(&config.id) {
                    config.script = Script::Gone;
                }
                self.listed.push(list(config, place, &own, cx));
            }
        }
        self.last = cx
            .global::<AppState>()
            .db
            .kv_get(&last_key(cx))
            .and_then(|text| {
                let (place, id) = text.split_once(':')?;
                let place = match place {
                    "workspace" => Place::Workspace,
                    "computer" => Place::Computer,
                    _ => return None,
                };
                Some((place, Uuid::parse_str(id).ok()?))
            });
        cx.notify();
    }

    pub fn listed(&self) -> &[Listed] {
        &self.listed
    }

    pub fn notes(&self) -> &[(Place, String)] {
        &self.notes
    }

    pub fn find(&self, place: Place, id: Uuid) -> Option<&Listed> {
        self.listed
            .iter()
            .find(|l| l.place == place && l.config.id == id)
    }

    /// The one used last in this workspace, or without one, if it is still there.
    pub fn last(&self) -> Option<&Listed> {
        self.last.and_then(|(place, id)| self.find(place, id))
    }

    pub fn set_last(&mut self, place: Place, id: Uuid, cx: &mut Context<Self>) {
        self.last = Some((place, id));
        let name = match place {
            Place::Workspace => "workspace",
            Place::Computer => "computer",
        };
        let db = cx.global::<AppState>().db.clone();
        if let Err(e) = db.kv_set(&last_key(cx), &format!("{name}:{id}")) {
            tracing::warn!(error = %e, "could not keep the last run configuration");
        }
        cx.notify();
    }

    /// Writes `now`, in place of `before` when it is not a new one.
    pub fn save(
        &mut self,
        before: Option<(Place, RunConfig)>,
        now: (Place, RunConfig),
        cx: &mut Context<Self>,
    ) -> Result<(), SaveError> {
        let (place, mut config) = now;
        config.workspace = match place {
            Place::Workspace => None,
            Place::Computer => workspace_of(&config, cx),
        };
        let mut outcome = Ok(());
        if let Some((old, before)) = before.as_ref().filter(|(old, _)| *old != place)
            && !load(*old, cx).configs.contains(before)
        {
            outcome = Err(SaveError::Changed);
        }
        if outcome.is_ok() {
            let written = change(place, cx, |doc| {
                let (there, _) = doc.configs();
                let same_place = before.as_ref().filter(|(old, _)| *old == place);
                outcome = if same_place.is_some_and(|(_, before)| !there.contains(before)) {
                    Err(SaveError::Changed)
                } else {
                    config.check(place, &there).map_err(SaveError::Unfit)
                };
                if outcome.is_ok() {
                    doc.set(&config);
                }
            });
            outcome = outcome.and(written.map_err(SaveError::Failed));
        }
        // The new one is there: only now does the old one go.
        if outcome.is_ok()
            && let Some((old, before)) = before.filter(|(old, _)| *old != place)
        {
            outcome = change(old, cx, |doc| doc.remove(before.id)).map_err(SaveError::Failed);
            if self.last == Some((old, before.id)) {
                self.set_last(place, config.id, cx);
            }
        }
        if outcome.is_ok() {
            self.lost.remove(&config.id);
        }
        self.refresh(cx);
        outcome
    }

    pub fn delete(&mut self, place: Place, id: Uuid, cx: &mut Context<Self>) -> Result<(), String> {
        let done = change(place, cx, |doc| doc.remove(id));
        self.refresh(cx);
        done
    }

    /// A file or folder was renamed or moved: the configurations go with it.
    pub fn script_moved(
        &mut self,
        from: &Path,
        to: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let shared = match workspace_state::current(cx).map(|w| w.read(cx).open.root.clone()) {
            None => Ok(()),
            Some(root) => change(Place::Workspace, cx, |doc| {
                for mut c in doc.configs().0 {
                    // One that left the workspace has no path there: it keeps the old one.
                    if let Script::Inside(rel) = &c.script
                        && let Some(new) = moved(&root.join(rel.as_str()), from, to)
                        && let Some(rel) = inside(&new, &root)
                    {
                        c.script = Script::Inside(rel);
                        doc.set(&c);
                    }
                }
            }),
        };
        let own = change(Place::Computer, cx, |doc| {
            for mut c in doc.configs().0 {
                if let Script::File(path) = &c.script
                    && let Some(new) = moved(path, from, to)
                {
                    c.script = Script::File(new);
                    c.workspace = workspace_of(&c, cx);
                    doc.set(&c);
                }
            }
        });
        self.refresh(cx);
        shared.and(own)
    }

    /// The console with this number was saved as a file, which it is from now on.
    pub fn console_became_file(
        &mut self,
        profile: Uuid,
        slot: i64,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        self.change_consoles(profile, cx, |s| {
            (s == slot).then(|| Script::File(path.to_path_buf()))
        });
    }

    pub fn console_closed(&mut self, profile: Uuid, slot: i64, cx: &mut Context<Self>) {
        self.change_consoles(profile, cx, |s| (s == slot).then_some(Script::Gone));
    }

    /// The consoles of `profile` that are not in `kept` are gone, and their numbers free.
    pub fn consoles_left(&mut self, profile: Uuid, kept: &[i64], cx: &mut Context<Self>) {
        self.change_consoles(profile, cx, |s| {
            (!kept.contains(&s)).then_some(Script::Gone)
        });
    }

    fn change_consoles(
        &mut self,
        profile: Uuid,
        cx: &mut Context<Self>,
        becomes: impl Fn(i64) -> Option<Script>,
    ) {
        let mut changed = Vec::new();
        let written = change(Place::Computer, cx, |doc| {
            for mut c in doc.configs().0 {
                if let Script::Console(slot) = c.script
                    && let Some(script) = becomes(slot)
                    && is_for(&c, profile, cx)
                {
                    c.script = script;
                    c.workspace = workspace_of(&c, cx);
                    doc.set(&c);
                    changed.push(c.id);
                }
            }
        });
        if let Err(e) = written {
            tracing::warn!(error = %e, "could not take a console out of its run configurations");
            self.lost.extend(changed.iter().copied());
        }
        if !changed.is_empty() {
            self.refresh(cx);
        }
    }
}

/// How a configuration names the connection `profile`: by the workspace's file when it is there.
pub(crate) fn source_ref(profile: Uuid, cx: &App) -> SourceRef {
    workspace_state::current(cx)
        .and_then(|w| w.read(cx).id_in_file(profile))
        .map_or(SourceRef::Computer(profile), SourceRef::Workspace)
}

/// `path` as a shared configuration names it.
pub(crate) fn inside(path: &Path, root: &Path) -> Option<RelPath> {
    path.strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .and_then(RelPath::new)
}

/// The workspace a personal configuration belongs to: the one its file or data source is in.
fn workspace_of(config: &RunConfig, cx: &App) -> Option<Uuid> {
    let Some(workspace) = workspace_state::current(cx) else {
        return config.workspace;
    };
    let workspace = workspace.read(cx);
    let open = workspace.open.doc.id();
    if config.workspace.is_some_and(|w| w != open) {
        return config.workspace;
    }
    let file_inside = matches!(&config.script, Script::File(p) if workspace.holds(p));
    (file_inside || matches!(config.source, SourceRef::Workspace(_))).then_some(open)
}

/// Whether a personal configuration's data source is the connection `profile`.
fn is_for(config: &RunConfig, profile: Uuid, cx: &App) -> bool {
    match config.source {
        SourceRef::Computer(id) => id == profile,
        SourceRef::Workspace(id) => workspace_state::current(cx).is_some_and(|w| {
            let w = w.read(cx);
            config.workspace == Some(w.open.doc.id())
                && w.source_in_file(id).is_some_and(|p| p.id == profile)
        }),
    }
}

fn list(config: RunConfig, place: Place, own: &[ConnectionProfile], cx: &App) -> Listed {
    let workspace = workspace_state::current(cx);
    let workspace = workspace.as_ref().map(|w| w.read(cx));
    let root = workspace.map(|w| w.open.root.as_path());
    let profile = match config.source {
        SourceRef::Computer(id) => own.iter().find(|p| p.id == id).cloned(),
        SourceRef::Workspace(id) => workspace
            .filter(|w| place == Place::Workspace || config.workspace == Some(w.open.doc.id()))
            .and_then(|w| w.source_in_file(id))
            .cloned(),
    };
    let (path, shown) = match &config.script {
        Script::Inside(rel) => (
            root.map(|root| root.join(rel.as_str())),
            rel.as_str().to_string(),
        ),
        Script::File(path) => (Some(path.clone()), path.display().to_string()),
        Script::Console(_) | Script::Gone => (None, String::new()),
    };
    let problem = match (&profile, &path) {
        _ if config.script == Script::Gone => Some(match place {
            Place::Workspace => t!("run-config-no-file"),
            Place::Computer => t!("run-config-console-gone"),
        }),
        (_, Some(path)) if root.is_some_and(|root| leads_out(path, root)) => {
            Some(t!("run-config-file-outside", file = shown))
        }
        (_, Some(path)) if !path.is_file() => Some(t!("run-config-file-gone", file = shown)),
        (None, _) => Some(t!("run-config-source-gone")),
        (Some(p), _) if p.ddl.is_some() => {
            Some(t!("run-config-source-ddl", source = p.name.clone()))
        }
        _ => None,
    };
    Listed {
        config,
        place,
        profile,
        path,
        problem,
    }
}
