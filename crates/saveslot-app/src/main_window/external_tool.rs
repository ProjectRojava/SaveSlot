//! From an external tool to its run (ADR-104): its values from the tab in front, a question about
//! unsaved changes, then a background task. Whatever stops it from starting is said by name.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, AppContext as _, AsyncWindowContext, Context, Entity, WeakEntity, Window};
use saveslot_core::external_tool::{
    ExternalTool, NotExpanded, Placeholder, ToolOutput, ToolProblem, could_be_misread,
};
use saveslot_core::tasks::{TaskKind, TaskState};
use saveslot_pg::tools::{Program, ToolEvent, ToolExit, ToolKiller, find_program, run_program};

use super::{MainWindow, TabView};
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::query_tab::{FileState, QueryTab};
use crate::state::AppState;
use crate::task_list::open_task_log;
use crate::task_manager::{NewTask, TaskManager};

/// What a tool may write into a console.
const MAX_CONSOLE: usize = 8 << 20;
/// A longer line is cut in the log, which is drawn as one text.
const MAX_LOG_LINE: usize = 2_000;
/// Lines taken over at once, before the window gets its turn.
const LINES_AT_ONCE: usize = 200;

/// Everything a run needs, from the moment the user chose it.
struct Run {
    name: String,
    program: String,
    arguments: Vec<String>,
    folder: PathBuf,
    /// The program and its arguments, to be read.
    shown: String,
    output: ToolOutput,
    /// For a console with the output.
    database: String,
}

/// Lets the task list stop the program, also while it is still being started.
#[derive(Default)]
struct Stop {
    cancelled: bool,
    killer: Option<ToolKiller>,
}

/// The file's name, for a sentence.
fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn text_of(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| t!("tools-path-not-text"))
}

fn shortened(mut line: String) -> String {
    if line.len() > MAX_LOG_LINE {
        let end = line.floor_char_boundary(MAX_LOG_LINE);
        line.truncate(end);
        line.push('…');
    }
    line
}

fn did_not_run(name: &str, why: String, window: &mut Window, cx: &mut App) {
    let title = t!("tools-not-run", tool = name.to_string());
    notify(window, cx, Notice::new(Severity::Warning, title, why));
}

impl MainWindow {
    /// Run `tool` on what is in front.
    pub fn run_external_tool(
        &mut self,
        tool: &ExternalTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let run = match self.prepare_tool(tool, cx) {
            Ok(run) => run,
            Err(why) => return did_not_run(&tool.name, why, window, cx),
        };
        let reads_file = tool.uses(Placeholder::File) || tool.uses(Placeholder::FileDir);
        let unsaved = self.query_in_front().filter(|q| {
            let file = q.read(cx).file();
            reads_file && file.is_some_and(|f| f.state() != FileState::Clean)
        });
        match unsaved.cloned() {
            Some(q) => self.ask_to_save_first(q, run, window, cx),
            None => self.start_tool(run, window, cx),
        }
    }

    fn query_in_front(&self) -> Option<&Entity<QueryTab>> {
        self.tabs.get(self.active?)?.query_view()
    }

    /// The database of the tab in front, else the connection's.
    fn database_in_front(&self, cx: &App) -> String {
        match self.active.and_then(|a| self.tabs.get(a)).map(|t| &t.view) {
            Some(TabView::Query(q)) => q.read(cx).database.clone(),
            Some(TabView::Table(relation, _)) => relation.database.clone(),
            _ => self.conns.read(cx).primary_database(),
        }
    }

    fn placeholder_value(&self, p: Placeholder, cx: &App) -> Result<String, String> {
        let profile = &self.conns.read(cx).profile;
        let networked = profile.is_networked();
        let of_source = |value: Option<String>, what: String| {
            let value = value.filter(|v| !v.trim().is_empty());
            let value = value.ok_or_else(|| {
                t!(
                    "tools-source-has-no",
                    source = profile.name.clone(),
                    what = what
                )
            })?;
            // The path of a file is only a path.
            if networked && could_be_misread(p, &value) {
                return Err(t!("tools-value-misread", value = value));
            }
            Ok(value)
        };
        let q = self.query_in_front().map(|q| q.read(cx));
        let file = q.and_then(QueryTab::file).map(|f| f.path.as_path());
        match p {
            Placeholder::File => {
                let path = file.ok_or_else(|| t!("tools-no-file"))?;
                if !path.is_file() {
                    return Err(t!("tools-file-gone", file = name_of(path)));
                }
                text_of(path)
            }
            Placeholder::FileDir => {
                let path = file.and_then(Path::parent);
                text_of(path.ok_or_else(|| t!("tools-no-file"))?)
            }
            Placeholder::Selection => q
                .and_then(|q| q.selected_text(cx))
                .ok_or_else(|| t!("tools-no-selection")),
            Placeholder::Host => {
                of_source(networked.then(|| profile.host.clone()), t!("tools-host"))
            }
            Placeholder::Port => of_source(
                networked.then(|| profile.port.to_string()),
                t!("tools-port"),
            ),
            Placeholder::User => {
                of_source(networked.then(|| profile.user.clone()), t!("tools-user"))
            }
            Placeholder::Db => {
                let database = match (&profile.ddl, &profile.sqlite) {
                    (Some(_), _) => None,
                    (None, Some(sqlite)) if !networked => Some(text_of(&sqlite.path)?),
                    _ => Some(self.database_in_front(cx)),
                };
                of_source(database, t!("tools-database"))
            }
        }
    }

    /// Fills the placeholders in, or says why this tool cannot run now.
    fn prepare_tool(&self, tool: &ExternalTool, cx: &App) -> Result<Run, String> {
        let expanded = tool
            .expand(|p| self.placeholder_value(p, cx))
            .map_err(|e| match e {
                NotExpanded::Unknown(name) => ToolProblem::Unknown(name).to_string(),
                NotExpanded::Missing { placeholder, why } => t!(
                    "tools-missing-value",
                    placeholder = placeholder.to_string(),
                    why = why
                ),
            })?;
        let folder = match expanded.folder {
            Some(folder) => {
                let folder = PathBuf::from(folder);
                if !folder.is_absolute() {
                    return Err(t!("tools-folder-not-full"));
                }
                folder
            }
            None => {
                let q = self.query_in_front().and_then(|q| q.read(cx).file());
                let of_file = q.and_then(|f| f.path.parent()).map(Path::to_path_buf);
                let workspace = crate::workspace_state::current(cx);
                let workspace = workspace.map(|w| w.read(cx).open.root.clone());
                [of_file, workspace, std::env::home_dir()]
                    .into_iter()
                    .flatten()
                    .find(|dir| dir.is_dir())
                    .ok_or_else(|| t!("tools-no-folder"))?
            }
        };
        Ok(Run {
            name: tool.name.clone(),
            program: tool.program.clone(),
            arguments: expanded.arguments,
            folder,
            shown: expanded.shown,
            output: tool.output,
            database: self.database_in_front(cx),
        })
    }

    /// A tool must not read an old text unnoticed.
    fn ask_to_save_first(
        &self,
        q: Entity<QueryTab>,
        run: Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = cx.entity();
        let file = q.read(cx).file().map(|f| f.name()).unwrap_or_default();
        let tool = run.name.clone();
        let run = Rc::new(RefCell::new(Some(run)));
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, q, run) = (me.clone(), q.clone(), run.clone());
            alert
                .title(t!("tools-save-first", file = file.clone()))
                .description(t!("tools-save-first-body", tool = tool.clone()))
                .ok_text(t!("tools-save-and-run"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let Some(run) = run.borrow_mut().take() else {
                        return true;
                    };
                    let (me, q) = (me.clone(), q.clone());
                    // Once this question is gone, which another one would be closed in place of.
                    window.defer(cx, move |window, cx| {
                        q.update(cx, |q, cx| {
                            let then = move |window: &mut Window, cx: &mut App| {
                                me.update(cx, |m, cx| m.start_tool(run, window, cx));
                            };
                            q.save_file_then(Box::new(then), window, cx);
                        });
                    });
                    true
                })
        });
    }

    fn start_tool(&mut self, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let wanted = run.program.clone();
            let found = cx.background_spawn(async move {
                let path = std::env::var_os("PATH").unwrap_or_default();
                let path: Vec<PathBuf> = std::env::split_paths(&path).collect();
                find_program(&wanted, &path)
            });
            match found.await {
                Some(program) => follow(this, program, run, cx).await,
                None => {
                    let why = t!("tools-not-found", program = run.program.clone());
                    cx.update(|window, cx| did_not_run(&run.name, why, window, cx))
                        .ok();
                }
            }
        })
        .detach();
    }
}

/// The program from its start to its end, as a background task.
async fn follow(
    main: WeakEntity<MainWindow>,
    program: PathBuf,
    run: Run,
    cx: &mut AsyncWindowContext,
) {
    let stop = Rc::new(RefCell::new(Stop::default()));
    let begun = cx.update(|window, cx| {
        let manager = TaskManager::global(cx);
        let stop = stop.clone();
        let id = manager.update(cx, |m, cx| {
            let task = NewTask {
                kind: TaskKind::Tool,
                title: run.name.clone(),
                detail: name_of(&program),
                unit: "lines",
                result: None,
            };
            let cancel = move |_: &mut App| {
                let mut stop = stop.borrow_mut();
                stop.cancelled = true;
                if let Some(killer) = &stop.killer {
                    killer.kill();
                }
            };
            let id = m.register(task, cancel, cx);
            m.start(id, cx);
            m.log(id, shortened(run.shown.clone()), cx);
            id
        });
        let log = (run.output == ToolOutput::Tasks).then(|| open_task_log(id, window, cx));
        (id, log, manager, cx.global::<AppState>().runtime.clone())
    });
    let Ok((id, log, manager, runtime)) = begun else {
        return;
    };
    let command = Program {
        program,
        args: run.arguments,
        folder: run.folder,
        keep: (run.output == ToolOutput::Console).then_some(MAX_CONSOLE),
    };
    let mut process = run_program(&runtime, command).await;
    {
        let mut stop = stop.borrow_mut();
        stop.killer = Some(process.killer());
        if stop.cancelled {
            process.kill();
        }
    }
    let mut total = 0;
    let exit = loop {
        let mut next = process.next().await;
        if next.is_none() {
            break None;
        }
        let (mut lines, mut exit) = (Vec::new(), None);
        while let Some(event) = next.take() {
            match event {
                ToolEvent::Line(line) => lines.push(shortened(line)),
                ToolEvent::Exit(x) => {
                    exit = Some(x);
                    break;
                }
            }
            if lines.len() < LINES_AT_ONCE {
                next = process.ready();
            }
        }
        total += lines.len() as u64;
        manager.update(cx, |m, cx| {
            lines.into_iter().for_each(|line| m.log(id, line, cx));
            m.set_progress(id, total, None, cx);
        });
        if exit.is_some() {
            break exit;
        }
        // A program that writes without a pause must not keep the window from drawing.
        cx.background_spawn(async {}).await;
    };
    let code = exit.as_ref().and_then(|x| x.code);
    tracing::info!(tool = %run.name, ?code, "an external tool ended");
    let cancelled = stop.borrow().cancelled;
    let (state, mut notice) = outcome(&run.name, exit.as_ref(), cancelled);
    let mut state = state;
    let text = exit.map(|x| x.stdout).unwrap_or_default();
    let shown = main.update_in(cx, |main, window, cx| {
        if state == TaskState::Done && run.output == ToolOutput::Console {
            if text.is_empty() {
                let title = t!("tools-wrote-nothing", tool = run.name.clone());
                notice = Some(Notice::new(
                    Severity::Info,
                    title,
                    t!("tools-wrote-nothing-body"),
                ));
            } else {
                main.new_query_tab(run.database.clone(), Some(text), window, cx);
            }
        }
        for (_, q, _) in main.file_tabs(cx) {
            q.update(cx, |q, cx| q.check_disk(window, cx));
        }
    });
    if shown.is_err() && state == TaskState::Done && run.output == ToolOutput::Console {
        state = TaskState::Failed(t!("tools-no-window"));
    }
    manager.update(cx, |m, cx| m.finish(id, state, cx));
    // While its log is on screen, that says how it ended.
    let is_shown = log.is_some_and(|log| log.upgrade().is_some());
    if let Some(notice) = notice.filter(|_| !is_shown) {
        cx.update(|window, cx| {
            let notice = match notice.severity {
                Severity::Error => {
                    notice.with_action(t!("tools-show-output"), move |window, cx| {
                        open_task_log(id, window, cx);
                    })
                }
                _ => notice,
            };
            notify(window, cx, notice);
        })
        .ok();
    }
}

/// How the task ends, and what is said about it.
fn outcome(name: &str, exit: Option<&ToolExit>, cancelled: bool) -> (TaskState, Option<Notice>) {
    let exit = match exit {
        Some(exit) if exit.success() => return (TaskState::Done, None),
        _ if cancelled => return (TaskState::Cancelled, None),
        exit => exit,
    };
    let tool = name.to_string();
    let (title, why) = match exit.map(|x| (x.code, x.error.clone())) {
        Some((_, Some(why))) => (t!("tools-not-finished", tool = tool), why),
        Some((Some(code), None)) => {
            let why = t!("tools-exit-code", code = code.to_string());
            let title = t!("tools-failed", tool = tool, code = code.to_string());
            let notice = Notice::new(Severity::Error, title, t!("tools-failed-body"));
            return (TaskState::Failed(why), Some(notice));
        }
        _ => (t!("tools-not-finished", tool = tool), t!("tools-ended")),
    };
    let notice = Notice::new(Severity::Error, title, why.clone());
    (TaskState::Failed(why), Some(notice))
}
