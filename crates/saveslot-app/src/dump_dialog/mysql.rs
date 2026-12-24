//! The MySQL and MariaDB part of the Back up and Restore dialog (16i): their program, the job it
//! describes and the options shown. Arguments come from [`saveslot_core::mysql_tools`].

use std::path::PathBuf;

use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{Context, ParentElement as _, Styled as _};
use saveslot_core::mysql_tools::{MyDumpOptions, MyTool, choose, dump_args, restore_args};
use saveslot_core::pg_tools::Content;
use saveslot_core::tasks::TaskKind;
use saveslot_core::{ConnectionProfile, EnvTag, MySqlFlavor, Secret};
use saveslot_pg::tools::{Script, ScriptSource, ToolCommand, find_my_tools};

use super::{DumpDialog, RunJob, ToolJob, Tools, choice, field, file_name, flag, row};
use crate::state::AppState;

impl DumpDialog {
    fn my_tool(&self) -> MyTool {
        if self.req.restore {
            MyTool::Client
        } else {
            MyTool::Dump
        }
    }

    pub(super) fn find_my_tool(&mut self, flavor: MySqlFlavor, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        let runtime = state.runtime.clone();
        let dir = state.settings.user.advanced.mysql_tools_dir.clone();
        let configured = (!dir.is_empty()).then(|| PathBuf::from(dir));
        let (server, tool) = (self.req.server, self.my_tool());
        self._tasks.push(cx.spawn(async move |this, cx| {
            let found = find_my_tools(&runtime, flavor, tool, configured).await;
            let chosen = choose(flavor, tool, &found, server);
            this.update(cx, |d, cx| {
                d.tools = Tools::MySql(chosen);
                cx.notify();
            })
            .ok();
        }));
    }

    fn missing(&self, flavor: MySqlFlavor) -> String {
        format!(
            "{} was not found. Install the client tools, or choose their folder in Settings \
             (Advanced).",
            self.my_tool().file_name(flavor, false)
        )
    }

    fn checked_my_tool(&self, flavor: MySqlFlavor) -> Result<PathBuf, String> {
        let chosen = match &self.tools {
            Tools::MySql(chosen) => chosen.as_ref(),
            _ => return Err("Still looking for the client tools…".into()),
        };
        let Some(c) = chosen else {
            return Err(self.missing(flavor));
        };
        if c.warning.is_some() && !self.old_tool_confirmed {
            return Err(
                "The tool is older than the server: confirm that you want to run it.".into(),
            );
        }
        Ok(c.found.path.clone())
    }

    /// The job the dialog describes. `path` and `database` are not empty.
    pub(super) fn mysql_job(
        &self,
        flavor: MySqlFlavor,
        connection: (ConnectionProfile, Option<Secret>),
        path: PathBuf,
        database: String,
        cx: &gpui_kit::App,
    ) -> Result<ToolJob, String> {
        let profile = &connection.0;
        let (kind, title, result, command) = if self.req.restore {
            if profile.read_only {
                return Err(
                    "This connection is read-only, so nothing can be restored into it.".into(),
                );
            }
            if !path.is_file() {
                return Err(format!("{} is not a file.", path.display()));
            }
            if profile.color == EnvTag::Prod && !self.production_confirmed {
                return Err("This is a production connection: confirm the restore first.".into());
            }
            let program = self.checked_my_tool(flavor)?;
            if !self.replace_confirmed {
                return Err("Confirm that tables in the file replace this database's.".into());
            }
            let title = format!("{} into {database}", file_name(&path));
            let command = ToolCommand {
                program,
                args: restore_args(&database).map_err(|e| e.to_string())?,
                connection: Some(connection),
                capture_stdout: false,
                script: Some(Script {
                    source: ScriptSource::File(path),
                    single_transaction: false,
                }),
            };
            (TaskKind::Restore, title, None, command)
        } else {
            if path.exists() {
                return Err(format!(
                    "{} already exists; choose a new name.",
                    path.display()
                ));
            }
            let mut o = MyDumpOptions::new(path.clone());
            o.content = self.content;
            o.single_transaction = self.single_transaction;
            o.routines = self.routines;
            o.triggers = self.triggers;
            o.events = self.events;
            o.tables = self.list(&self.tables, cx);
            o.exclude_tables = self.list(&self.exclude_tables, cx);
            o.extra = self.extra.read(cx).value().to_string();
            let args = dump_args(&o, flavor, &database).map_err(|e| e.to_string())?;
            let command = ToolCommand {
                program: self.checked_my_tool(flavor)?,
                args,
                connection: Some(connection),
                capture_stdout: false,
                script: None,
            };
            let title = format!("{database} to {}", file_name(&path));
            (TaskKind::Dump, title, Some(path), command)
        };
        Ok(ToolJob {
            kind,
            title,
            database,
            result,
            run: RunJob::Tool {
                command,
                list: None,
            },
        })
    }

    /// The rows between the file and the confirmations.
    pub(super) fn mysql_body(
        &self,
        mut body: gpui_kit::Div,
        flavor: MySqlFlavor,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let (muted, danger, warning) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().warning,
        );
        let line = match &self.tools {
            Tools::MySql(Some(c)) => Label::new(format!(
                "{} {} at {}",
                self.my_tool().file_name(flavor, false),
                c.found.version,
                c.found.path.display()
            ))
            .text_color(muted),
            Tools::MySql(None) => Label::new(self.missing(flavor)).text_color(danger),
            _ => Label::new("Looking for the client tools…").text_color(muted),
        };
        body = body.child(row("Tool").child(line));
        if let Tools::MySql(Some(c)) = &self.tools
            && let Some(w) = c.warning.clone()
        {
            body = body.child(Label::new(w).text_color(warning)).child(flag(
                "old-tool-ok",
                "Run it anyway",
                self.old_tool_confirmed,
                cx,
                |d, v| d.old_tool_confirmed = v,
            ));
        }
        if self.req.restore {
            return body
                .child(row("Into database").child(field(&self.database, 240.)))
                .child(
                    Label::new(
                        "A SQL file runs from the top and stops at the first error. Each \
                         structure change is committed at once, so a failed restore can leave \
                         part of the file applied.",
                    )
                    .text_color(muted),
                );
        }
        let contents = h_flex().gap_1().children(
            [
                (Content::All, "Everything"),
                (Content::SchemaOnly, "Structure only"),
                (Content::DataOnly, "Data only"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (c, label))| {
                choice(("content", i), label, self.content == c, cx, move |d| {
                    d.content = c
                })
            }),
        );
        let options = v_flex().gap_1().child(
            h_flex()
                .gap_3()
                .flex_wrap()
                .child(flag(
                    "single-tx",
                    "Single transaction",
                    self.single_transaction,
                    cx,
                    |d, v| d.single_transaction = v,
                ))
                .child(flag("routines", "Routines", self.routines, cx, |d, v| {
                    d.routines = v
                }))
                .child(flag("triggers", "Triggers", self.triggers, cx, |d, v| {
                    d.triggers = v
                }))
                .child(flag("events", "Events", self.events, cx, |d, v| {
                    d.events = v
                })),
        );
        body.child(row("Database").child(field(&self.database, 240.)))
            .child(row("Tables").child(field(&self.tables, 460.)))
            .child(row("Leave out tables").child(field(&self.exclude_tables, 460.)))
            .child(row("Content").child(contents))
            .child(row("Options").child(options))
            .child(row("Extra arguments").child(field(&self.extra, 460.)))
    }
}
