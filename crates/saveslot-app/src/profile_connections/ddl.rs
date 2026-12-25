//! A folder of DDL files as a data source: read into a model off the UI thread, and read again
//! whenever something in it changes. The session gets the model too, so that everything asked of
//! it is answered from the files. The folder is only read, and nothing of it is cached: the files
//! are the source.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::component::select::SelectItem;
use gpui_kit::{AppContext as _, Context, SharedString, Task};
use saveslot_core::{ConnectionProfile, dialect_for};
use saveslot_model::{DatabaseModel, ModelIndex, ObjectId};
use saveslot_pg::SessionHandle;
use saveslot_schema::{DdlFile, Places, ReadModel, Report, ReportKind, read_ddl};
use saveslot_store::{DdlFolder, DdlFolderError, Watcher, is_sql_file, read_ddl_folder};

use super::{ModelPhase, ProfileConnections, ProfileEvent, unix_now};
use crate::i18n::t;

/// How often reported changes are taken in.
const EVERY: Duration = Duration::from_millis(500);

/// What a DDL folder has beside the model of its one database.
pub struct DdlState {
    /// The folder of the last good read without links, as the files of a workspace are known: one
    /// file is one tab whichever way it is opened.
    root: Option<PathBuf>,
    /// What the last good read left out: statements and files not read, and statements skipped on
    /// purpose. By file and line; those about no file come last. Another list only when a read
    /// found other reports.
    pub reports: Arc<[Report]>,
    /// How many of `reports` are about something the model lacks.
    unread: usize,
    places: Places,
    /// The folder of the workspace the data source belongs to, which it must not lead out of.
    workspace: Option<PathBuf>,
    watch: Option<Watch>,
    reading: Option<Reading>,
    /// Looks for changes now and then.
    follow: Option<Task<()>>,
    /// Changes are not taken in before this, so that a folder that is slow to read and is written
    /// to all the time is not read without a pause. Reading it when asked does not wait.
    rest_until: Option<Instant>,
    /// The folder was not there, so it may be another one when it is there again.
    missing: bool,
    /// The user knows that the folder cannot be read.
    lost_said: bool,
    /// The user knows that the folder cannot be watched.
    polling_said: bool,
    #[cfg(test)]
    reads: usize,
}

struct Watch {
    watcher: Watcher,
    of: Watched,
}

/// Which folder is watched. Some systems watch the folder itself, not its path: one that was
/// deleted and made again has to be watched anew, and is told apart by when it was created.
#[derive(Clone, PartialEq, Eq)]
struct Watched {
    /// Without links, as the changed paths are reported.
    real: PathBuf,
    created: Option<SystemTime>,
}

struct Reading {
    /// When it got to the files; from then on it may miss a change.
    begun: Option<Instant>,
    again: bool,
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// One read of the folder, for a background thread.
struct Job {
    profile: ConnectionProfile,
    workspace: Option<PathBuf>,
    /// What is watched already; `None` to start anew.
    watched: Option<Watched>,
    shown: Option<Arc<DatabaseModel>>,
    cancel: Arc<AtomicBool>,
}

struct Done {
    /// Set when another folder is watched from now on.
    watch: Option<Watch>,
    missing: bool,
    read: Result<Read, String>,
}

struct Read {
    /// `None` when the files say what is shown already.
    changed: Option<(Arc<DatabaseModel>, Arc<ModelIndex>)>,
    /// By file and line.
    reports: Arc<[Report]>,
    unread: usize,
    places: Places,
    /// The folder without links.
    root: Option<PathBuf>,
}

impl DdlState {
    /// `None` for a profile that is not a DDL folder.
    pub(super) fn new(profile: &ConnectionProfile, workspace: Option<PathBuf>) -> Option<Self> {
        profile.ddl.is_some().then(|| Self {
            root: None,
            reports: Arc::default(),
            unread: 0,
            places: Places::default(),
            workspace,
            watch: None,
            reading: None,
            follow: None,
            rest_until: None,
            missing: false,
            lost_said: false,
            polling_said: false,
            #[cfg(test)]
            reads: 0,
        })
    }

    /// Stop reading and watching: the window closes.
    pub(super) fn stop(&mut self) {
        self.follow = None;
        self.reading = None;
        self.watch = None;
    }

    #[cfg(test)]
    pub fn reads_for_test(&self) -> usize {
        self.reads
    }

    #[cfg(test)]
    pub fn watching_for_test(&self) -> bool {
        self.watch.is_some()
    }

    /// The running read, as if it had got to the files `earlier` than it did.
    #[cfg(test)]
    pub fn backdate_read_for_test(&mut self, earlier: Duration) {
        let begun = self.reading.as_mut().and_then(|r| r.begun.as_mut());
        let begun = begun.expect("a read that has begun");
        *begun = begun
            .checked_sub(earlier)
            .expect("after the start of the clock");
    }

    #[cfg(test)]
    pub fn cancel_for_test(&self) -> Option<Arc<AtomicBool>> {
        self.reading.as_ref().map(|r| r.cancel.clone())
    }
}

impl Watch {
    fn start(of: Watched) -> Self {
        Self {
            watcher: Watcher::start(std::slice::from_ref(&of.real)),
            of,
        }
    }

    /// The folder and what was reported in it since the last call.
    fn drain(&self) -> Option<(PathBuf, Vec<PathBuf>)> {
        let changed = self.watcher.drain();
        (!changed.is_empty()).then(|| (self.of.real.clone(), changed))
    }
}

/// Whether what was reported at `path` may change what the reader of the folder `root` finds.
/// A folder that is moved in or out is reported alone, without its files, and so is a link; what
/// is gone may have been either. Only a file that is there and is not `.sql` is known to say
/// nothing. For a background thread.
fn is_change(root: &Path, path: &Path) -> bool {
    !in_git(root, path)
        && (is_sql_file(path) || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
}

/// Whether `path` is Git's own, which the reader leaves out.
fn in_git(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .is_ok_and(|inside| inside.components().any(|c| c.as_os_str() == ".git"))
}

/// The files as the DDL reader takes them, and a report for each thing that could not be read.
pub(crate) fn ddl_files(folder: DdlFolder) -> (Vec<DdlFile>, Vec<Report>) {
    let files = folder
        .files
        .into_iter()
        .map(|f| DdlFile {
            name: f.name,
            text: f.text,
        })
        .collect();
    let unread = folder
        .unread
        .into_iter()
        .map(|u| Report {
            kind: ReportKind::Unsupported,
            // A `read_first` entry that names nothing is at no line of a file.
            line: u64::from(!u.entry),
            file: u.name,
            message: u.why,
            // The whole file, not a statement of it.
            statement: String::new(),
        })
        .collect();
    (files, unread)
}

/// The file to open for a report that names `path`, inside the folder `root`. A report may name a
/// link, which may lead anywhere, or a pipe, which would never end: neither is read. For a
/// background thread.
pub(crate) fn report_file(root: &Path, path: PathBuf) -> Result<PathBuf, String> {
    // What cannot be looked at is left to opening, which says why.
    let Ok(real) = std::fs::canonicalize(&path) else {
        return Ok(path);
    };
    if !real.starts_with(root) {
        return Err(t!(
            "ddl-problems-outside",
            file = path.display().to_string()
        ));
    }
    if !real.is_file() {
        return Err(t!(
            "ddl-problems-not-a-file",
            file = path.display().to_string()
        ));
    }
    Ok(real)
}

/// The profile to read for `p`, whose folder must be inside `workspace` when it belongs to one. A
/// committed file must not make SaveSlot read elsewhere, and a link can appear at any time: call
/// this right before every [`read_source`]. For a background thread.
pub(crate) fn confined(
    p: &ConnectionProfile,
    workspace: Option<&Path>,
) -> Result<ConnectionProfile, String> {
    let mut p = p.clone();
    if let (Some(workspace), Some(ddl)) = (workspace, &mut p.ddl) {
        let real = real_folder(&ddl.path)?;
        if !real.starts_with(workspace) {
            return Err(t!(
                "ddl-folder-outside-workspace",
                folder = ddl.path.display().to_string()
            ));
        }
        // What was checked is what is read.
        ddl.path = real;
    }
    Ok(p)
}

/// `path` without links.
fn real_folder(path: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).map_err(|e| {
        match e.kind() {
            std::io::ErrorKind::NotFound => DdlFolderError::Missing(path.to_owned()),
            _ => DdlFolderError::Unreadable(path.to_owned(), e),
        }
        .to_string()
    })
}

/// The folder of the DDL data source `p` as a model, with what could not be read among the
/// reports. For a background thread. A profile that can come from a workspace goes through
/// [`confined`] first.
pub(crate) fn read_source(p: &ConnectionProfile, cancel: &AtomicBool) -> Result<ReadModel, String> {
    let Some(settings) = &p.ddl else {
        return Err(t!("ddl-folder-not-one", name = p.name.clone()));
    };
    settings.check_full_path().map_err(|e| e.to_string())?;
    let folder =
        read_ddl_folder(&settings.path, &settings.read_first, cancel).map_err(|e| e.to_string())?;
    let (files, mut reports) = ddl_files(folder);
    if cancel.load(Ordering::Relaxed) {
        return Err(DdlFolderError::Cancelled.to_string());
    }
    let schema = settings.default_schema(p.engine);
    let mut read = read_ddl(p.engine, &p.database, Some(&schema), &files);
    reports.append(&mut read.reports);
    read.reports = reports;
    Ok(read)
}

/// The schema of names without one in the folder of the DDL data source `p`.
pub(crate) fn default_schema(p: &ConnectionProfile) -> Option<String> {
    p.ddl.as_ref().map(|ddl| ddl.default_schema(p.engine))
}

/// Reads the folder of `p` as opening it would, and says what it found. For a background thread.
pub(crate) fn test_folder(
    p: &ConnectionProfile,
    workspace: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let read = read_source(&confined(p, workspace)?, cancel)?;
    Ok(found(&read))
}

/// The reports of what the model lacks, as opposed to what was skipped on purpose.
fn not_read(reports: &[Report]) -> impl Iterator<Item = &Report> {
    reports.iter().filter(|r| r.kind == ReportKind::Unsupported)
}

/// "2 objects in 1 schema, 1 statement not read".
fn found(read: &ReadModel) -> String {
    let schemas = &read.model.schemas;
    let objects = read.model.shared.len() + schemas.iter().map(|s| s.objects.len()).sum::<usize>();
    let used = schemas.iter().filter(|s| !s.objects.is_empty()).count();
    let mut said = t!(
        "ddl-folder-found",
        objects = t!("ddl-folder-objects", count = objects),
        schemas = t!("ddl-folder-schemas", count = used)
    );
    // Said by what each is about, so that the parts add up to the count of the open folder.
    let (mut statements, mut files, mut references) = (0, 0, 0);
    for r in not_read(&read.reports) {
        // Without a file it is about the model as a whole, without a statement about a whole file.
        match (r.file.is_empty(), r.statement.is_empty()) {
            (true, _) => references += 1,
            (false, true) => files += 1,
            (false, false) => statements += 1,
        }
    }
    for (key, count) in [
        ("ddl-folder-statements-unread", statements),
        ("ddl-folder-files-unread", files),
        ("ddl-folder-references-missing", references),
    ] {
        if count > 0 {
            said = format!("{said}, {}", t!(key, count = count));
        }
    }
    said
}

/// Sets when the schemas and objects of `model` were read.
fn stamp(model: &mut DatabaseModel, at: u64) {
    for schema in &mut model.schemas {
        schema.introspected_at = at;
        for object in &mut schema.objects {
            object.meta.introspected_at = at;
        }
    }
}

impl Job {
    fn run(self) -> Done {
        let folder = self.profile.ddl.as_ref().map(|ddl| &ddl.path);
        let missing = folder.is_some_and(|path| real_folder(path).is_err());
        let profile = match confined(&self.profile, self.workspace.as_deref()) {
            Ok(profile) => profile,
            Err(why) => {
                return Done {
                    watch: None,
                    missing,
                    read: Err(why),
                };
            }
        };
        // Watch first, so nothing changes unnoticed while the files are read.
        let watch = self.watch(&profile);
        Done {
            watch,
            missing,
            read: self.read(&profile),
        }
    }

    /// Watches the folder unless it is watched already. One that is not there is an error of the
    /// read.
    fn watch(&self, profile: &ConnectionProfile) -> Option<Watch> {
        let real = real_folder(&profile.ddl.as_ref()?.path).ok()?;
        let created = std::fs::metadata(&real).and_then(|m| m.created()).ok();
        let of = Watched { real, created };
        (self.watched.as_ref() != Some(&of)).then(|| Watch::start(of))
    }

    fn read(&self, profile: &ConnectionProfile) -> Result<Read, String> {
        let ReadModel {
            mut model,
            mut reports,
            places,
        } = read_source(profile, &self.cancel)?;
        reports.sort_by(|a, b| {
            (a.file.is_empty(), &a.file, a.line).cmp(&(b.file.is_empty(), &b.file, b.line))
        });
        let folder = profile.ddl.as_ref().map(|ddl| real_folder(&ddl.path));
        // Compared as if read at the same time: when it was read is not in the files.
        let same = self.shown.as_ref().is_some_and(|shown| {
            let then = shown.schemas.first().map_or(0, |s| s.introspected_at);
            stamp(&mut model, then);
            **shown == model
        });
        let changed = (!same).then(|| {
            stamp(&mut model, unix_now());
            let index = ModelIndex::build(&model, dialect_for(profile.engine));
            (Arc::new(model), Arc::new(index))
        });
        Ok(Read {
            changed,
            unread: not_read(&reports).count(),
            reports: reports.into(),
            places,
            root: folder.transpose()?,
        })
    }
}

/// A database in a choice: chosen by its name, shown by its label.
#[derive(Clone, PartialEq)]
pub struct DatabaseChoice {
    pub name: String,
    label: SharedString,
}

impl SelectItem for DatabaseChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &String {
        &self.name
    }
}

impl ProfileConnections {
    pub fn database_choice(&self, database: &str) -> DatabaseChoice {
        DatabaseChoice {
            name: database.to_owned(),
            label: self.database_label(database).into(),
        }
    }

    /// What the user calls `database`: a DDL folder's one database goes by the data source's name.
    /// Its own name, which virtual keys, mappings and drafts are stored under, stays as it was
    /// when the data source is renamed.
    pub fn database_label(&self, database: &str) -> String {
        match &self.ddl {
            Some(_) => self.profile.name.clone(),
            None => database.to_owned(),
        }
    }

    /// The folder of the last good read, without links: the files of reports and places are in it.
    pub fn folder_root(&self) -> Option<&Path> {
        self.ddl.as_ref()?.root.as_deref()
    }

    /// How many statements and files of the folder are missing from the model.
    pub fn unread_count(&self) -> usize {
        self.ddl.as_ref().map_or(0, |ddl| ddl.unread)
    }

    /// The file and line (from 1) that create an object of a DDL folder, or its index `part`.
    pub fn place_of(&self, id: &ObjectId, part: Option<&str>) -> Option<(PathBuf, u64)> {
        let ddl = self.ddl.as_ref()?;
        let place = ddl.places.get(id, part)?;
        Some((ddl.root.as_ref()?.join(&place.file), place.line))
    }

    /// Gives `session` the structure that was read last, which a new session does not have. Does
    /// nothing for a data source with a server.
    pub(super) fn hand_structure_to(&self, session: &SessionHandle) {
        if self.ddl.is_some()
            && let Some(model) = self
                .models
                .get(&self.primary_database())
                .and_then(|m| m.model.clone())
        {
            session.set_structure(model);
        }
    }

    /// Reads the folder the first time it is asked for and then follows it; `force` reads it now.
    pub(super) fn load_folder(&mut self, force: bool, cx: &mut Context<Self>) {
        // It is for a load from a server.
        self.pending_action = None;
        let db = self.primary_database();
        let state = self.models.entry(db).or_default();
        if state.phase != ModelPhase::Unloaded && !force {
            return;
        }
        if state.model.is_none() {
            state.phase = ModelPhase::Loading;
        }
        state.progress = Some(t!("ddl-folder-reading"));
        if let Some(ddl) = &mut self.ddl {
            // Whoever asks is told, also when nothing has changed.
            ddl.lost_said = false;
            if ddl.follow.is_none() {
                ddl.follow = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(EVERY).await;
                        let now = cx.background_executor().now();
                        let Ok(reported) = this.update(cx, |t, _| t.take_changes(now)) else {
                            return;
                        };
                        let Some((root, paths)) = reported else {
                            continue;
                        };
                        let changed = cx
                            .background_spawn(async move {
                                paths.iter().any(|path| is_change(&root, path))
                            })
                            .await;
                        if changed && this.update(cx, |t, cx| t.read_folder(cx)).is_err() {
                            return;
                        }
                    }
                }));
            }
        }
        self.read_folder(cx);
        cx.notify();
    }

    /// What was reported and is due to be looked at. While a folder is read or rests, reports
    /// stay with the watcher, so none is lost.
    fn take_changes(&self, now: Instant) -> Option<(PathBuf, Vec<PathBuf>)> {
        let ddl = self.ddl.as_ref()?;
        if ddl.reading.is_some() || ddl.rest_until.is_some_and(|until| now < until) {
            return None;
        }
        ddl.watch.as_ref()?.drain()
    }

    /// Reads the whole folder: later statements change earlier objects. While a read is running,
    /// one more follows it.
    fn read_folder(&mut self, cx: &mut Context<Self>) {
        let Some(ddl) = &mut self.ddl else { return };
        if let Some(reading) = &mut ddl.reading {
            reading.again |= reading.begun.is_some();
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let now = cx.background_executor().now();
            let Ok(Some(job)) = this.update(cx, |t, _| t.begin_read(now)) else {
                return;
            };
            let done = cx.background_spawn(async move { job.run() }).await;
            this.update(cx, |t, cx| t.folder_read(done, cx)).ok();
        });
        ddl.reading = Some(Reading {
            begun: None,
            again: false,
            cancel: Arc::default(),
            _task: task,
        });
    }

    fn begin_read(&mut self, now: Instant) -> Option<Job> {
        let shown = self
            .models
            .get(&self.primary_database())
            .and_then(|m| m.model.clone());
        let ddl = self.ddl.as_mut()?;
        let reading = ddl.reading.as_mut()?;
        reading.begun = Some(now);
        #[cfg(test)]
        {
            ddl.reads += 1;
        }
        Some(Job {
            profile: self.profile.clone(),
            workspace: ddl.workspace.clone(),
            watched: ddl
                .watch
                .as_ref()
                .filter(|_| !ddl.missing)
                .map(|w| w.of.clone()),
            shown,
            cancel: reading.cancel.clone(),
        })
    }

    fn folder_read(&mut self, done: Done, cx: &mut Context<Self>) {
        let db = self.primary_database();
        let Some(ddl) = &mut self.ddl else { return };
        let now = cx.background_executor().now();
        let reading = ddl.reading.take();
        // As long again as the read took.
        ddl.rest_until = reading
            .as_ref()
            .and_then(|r| r.begun)
            .map(|begun| now + now.saturating_duration_since(begun));
        let again = reading.is_some_and(|r| r.again);
        ddl.missing = done.missing;
        if let Some(watch) = done.watch {
            if let Some(why) = watch.watcher.fallback()
                && !std::mem::replace(&mut ddl.polling_said, true)
            {
                cx.emit(ProfileEvent::Notice {
                    title: t!("workspace-polling").into(),
                    text: why.to_owned().into(),
                });
            }
            ddl.watch = Some(watch);
        }
        let state = self.models.entry(db.clone()).or_default();
        // Nothing in the window changes when the files say what they said before.
        let mut tell = state.progress.take().is_some();
        match done.read {
            Ok(read) => {
                ddl.lost_said = false;
                tell |= state.stale_error.take().is_some();
                tell |= ddl.places != read.places;
                if ddl.reports != read.reports {
                    tell = true;
                    ddl.reports = read.reports;
                    ddl.unread = read.unread;
                }
                ddl.places = read.places;
                ddl.root = read.root;
                if let Some((model, index)) = read.changed {
                    // Before the window shows it, so that what it then asks is answered from it.
                    self.session.set_structure(model.clone());
                    self.set_model(&db, model, index, cx);
                }
            }
            Err(why) => {
                if state.model.is_some() {
                    tell |= state.stale_error.as_ref() != Some(&why);
                    if !std::mem::replace(&mut ddl.lost_said, true) {
                        cx.emit(ProfileEvent::Notice {
                            title: t!("ddl-folder-not-read").into(),
                            text: t!("ddl-folder-kept", why = why.clone()).into(),
                        });
                    }
                    state.stale_error = Some(why);
                } else {
                    let failed = ModelPhase::Failed(why);
                    tell |= state.phase != failed;
                    state.phase = failed;
                }
            }
        }
        if tell {
            cx.notify();
        }
        if again {
            self.read_folder(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_the_reader_ignores_is_not_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tables.log")).unwrap();
        for name in ["build.log", "sql", "a.sql", "b.SQL"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        for name in ["build.log", "sql"] {
            assert!(!is_change(root, &root.join(name)), "{name}");
        }
        // A folder is reported alone when it is moved in, and what is gone may have been one.
        for name in ["a.sql", "b.SQL", "tables.log", "gone", ""] {
            assert!(is_change(root, &root.join(name)), "{name}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("build.log"), root.join("link")).unwrap();
            assert!(is_change(root, &root.join("link")));
        }
    }

    #[test]
    fn what_git_writes_for_itself_is_not_a_change() {
        let root = Path::new("/w/.git/db");
        assert!(in_git(root, &root.join(".git/index")));
        assert!(in_git(root, &root.join("vendor/.git")));
        for path in ["a.sql", ".gitignore", "tables", ""] {
            assert!(!in_git(root, &root.join(path)), "{path}");
        }
        // Reported in another spelling: rather one read too many than a change missed.
        assert!(!in_git(root, Path::new("/elsewhere/.git/index")));
    }
}
