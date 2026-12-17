//! CockroachDB backup, restore, export and import (Phase 15r, ADR-077): choose the kind and the
//! destination, read the statement (credentials and the passphrase masked), and start the job.
//! The job id opens in the jobs tab. What was typed lives only in this dialog: the preview, the
//! history and every message use the masked text.

use crate::i18n::t;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Task, Window, div, px,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::{EnvTag, RelationRef};
use saveslot_schema::{
    BackupOptions, Built, ExportFormat, ImportFormat, JobScope, RestoreOptions, scrub, show_backups,
};
use saveslot_store::HistoryEntry;

use crate::profile_connections::ProfileConnections;
use crate::state::AppState;

pub enum JobDialogEvent {
    OpenInConsole {
        database: String,
        sql: String,
    },
    /// The job started; show the jobs tab.
    Started {
        database: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Backup,
    Restore,
    Export,
    Import,
}

pub struct CockroachJobDialog {
    conns: Entity<ProfileConnections>,
    table: RelationRef,
    kind: Kind,
    scope: usize,
    uri: Entity<InputState>,
    as_of: Entity<InputState>,
    passphrase: Entity<InputState>,
    kms: Entity<InputState>,
    /// The backups `SHOW BACKUPS IN` listed for the destination, newest last.
    backups: Vec<String>,
    backup_name: Entity<InputState>,
    new_db: Entity<InputState>,
    query: Entity<InputState>,
    files: Entity<InputState>,
    revision_history: bool,
    incremental: bool,
    skip_fks: bool,
    export_format: ExportFormat,
    import_format: ImportFormat,
    confirmed: bool,
    running: bool,
    message: Option<String>,
    _task: Option<Task<()>>,
}

impl EventEmitter<JobDialogEvent> for CockroachJobDialog {}

impl CockroachJobDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        table: RelationRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |hint: &str, masked: bool| {
            let h = hint.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(h).masked(masked))
        };
        Self {
            conns,
            table,
            kind: Kind::Backup,
            scope: 0,
            uri: input(
                "nodelocal://1/backups or s3://bucket/path?AUTH=implicit",
                false,
            ),
            as_of: input("AS OF SYSTEM TIME, e.g. -10s (optional)", false),
            passphrase: input("Encryption passphrase (optional)", true),
            kms: input("Or a KMS key URI (optional)", true),
            backups: Vec::new(),
            backup_name: input(
                "Backup to restore, e.g. /2026/12/14-115024.79 (blank: the latest)",
                false,
            ),
            new_db: input("Restore the database under this name (optional)", false),
            query: input("Export a query instead of the table (optional)", false),
            files: input("Files to import, comma-separated URIs", false),
            revision_history: false,
            incremental: false,
            skip_fks: false,
            export_format: ExportFormat::Csv,
            import_format: ImportFormat::Csv,
            confirmed: false,
            running: false,
            message: None,
            _task: None,
        }
    }

    fn text(&self, e: &Entity<InputState>, cx: &gpui_kit::App) -> String {
        e.read(cx).value().to_string()
    }

    fn opt(&self, e: &Entity<InputState>, cx: &gpui_kit::App) -> Option<String> {
        Some(self.text(e, cx).trim().to_owned()).filter(|s| !s.is_empty())
    }

    fn job_scope(&self) -> JobScope {
        match self.scope {
            0 => JobScope::Table {
                schema: self.table.schema.clone(),
                name: self.table.name.clone(),
            },
            1 => JobScope::Database(self.table.database.clone()),
            _ => JobScope::Cluster,
        }
    }

    /// The statement as typed (`run`, with the secrets) and as shown.
    pub fn built(&self, cx: &gpui_kit::App) -> Result<Built, String> {
        let uri = self.text(&self.uri, cx);
        let scope = self.job_scope();
        match self.kind {
            Kind::Backup => saveslot_schema::backup(
                &scope,
                &BackupOptions {
                    uri,
                    as_of: self.opt(&self.as_of, cx),
                    revision_history: self.revision_history,
                    incremental: self.incremental,
                    passphrase: self.opt(&self.passphrase, cx),
                    kms: self.opt(&self.kms, cx),
                },
            ),
            Kind::Restore => saveslot_schema::restore(
                &scope,
                &RestoreOptions {
                    uri,
                    backup: self.opt(&self.backup_name, cx),
                    new_db_name: self.opt(&self.new_db, cx),
                    skip_missing_foreign_keys: self.skip_fks,
                    passphrase: self.opt(&self.passphrase, cx),
                    kms: self.opt(&self.kms, cx),
                },
            ),
            Kind::Export => {
                let query = self.opt(&self.query, cx);
                let table = query
                    .is_none()
                    .then_some((self.table.schema.as_str(), self.table.name.as_str()));
                saveslot_schema::export(table, query.as_deref(), self.export_format, &uri)
            }
            Kind::Import => {
                let files: Vec<String> = self
                    .text(&self.files, cx)
                    .split(',')
                    .map(|f| f.trim().to_owned())
                    .filter(|f| !f.is_empty())
                    .collect();
                saveslot_schema::import_into(
                    (self.table.schema.as_str(), self.table.name.as_str()),
                    &[],
                    self.import_format,
                    &files,
                )
            }
        }
        .map_err(|e| e.to_string())
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let prod = self.conns.read(cx).profile.color == EnvTag::Prod;
        if self.conns.read(cx).profile.read_only {
            self.message =
                Some("This connection is read-only, so no job can be started on it.".into());
        } else if prod && !self.confirmed {
            self.message = Some("This is a production connection: confirm first.".into());
        } else if let Ok(b) = self.built(cx) {
            self.start(b, cx);
            return;
        }
        cx.notify();
    }

    /// Ask the destination which backups it holds (`SHOW BACKUPS IN`). A read: it is not written
    /// to the history, and a failure is shown with the credentials scrubbed.
    fn list_backups(&mut self, cx: &mut Context<Self>) {
        let uri = self.text(&self.uri, cx);
        let b = match show_backups(&uri) {
            Ok(b) => b,
            Err(e) => {
                self.message = Some(e.0);
                cx.notify();
                return;
            }
        };
        let weak = self.conns.downgrade();
        let db = self.table.database.clone();
        self.message = Some("Listing backups…".into());
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = async {
                let tag = ActionTag::new(t!("action-list-backups"));
                let s = ProfileConnections::session_in(&weak, cx, &db, &tag).await?;
                s.query(&b.run, 500).await
            }
            .await;
            this.update(cx, |t, cx| {
                match res {
                    Ok(rs) => {
                        t.backups = rs
                            .rows
                            .iter()
                            .filter_map(|r| r.first().and_then(|c| c.as_str()).map(str::to_owned))
                            .collect();
                        t.message = Some(if t.backups.is_empty() {
                            "No backups there.".into()
                        } else {
                            format!("{} backup(s): pick one.", t.backups.len())
                        });
                    }
                    Err(e) => {
                        t.backups.clear();
                        t.message = Some(scrub(&crate::grid::error_text(&e)));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    #[cfg(test)]
    pub fn list_backups_for_test(&mut self, cx: &mut Context<Self>) {
        self.list_backups(cx);
    }

    #[cfg(test)]
    pub fn backups_for_test(&self) -> &[String] {
        &self.backups
    }

    fn start(&mut self, b: Built, cx: &mut Context<Self>) {
        self.running = true;
        self.message = None;
        // The history keeps the masked statement only.
        if let Err(e) = cx.global::<AppState>().history.append(HistoryEntry {
            ts: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            profile_id: self.conns.read(cx).profile.id.to_string(),
            database: self.table.database.clone(),
            sql: b.shown.clone(),
            duration_ms: 0,
            outcome: "unknown".into(),
            rows: None,
            truncated: false,
        }) {
            tracing::warn!(error = %scrub(&e.to_string()), "could not write query history");
        }
        let weak = self.conns.downgrade();
        let db = self.table.database.clone();
        let run = b.run;
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = async {
                let tag = ActionTag::new(t!("action-start-job"));
                let s = ProfileConnections::session_in(&weak, cx, &db, &tag).await?;
                s.query(&run, 5).await
            }
            .await;
            drop(run);
            this.update(cx, |t, cx| {
                t.running = false;
                match res {
                    Ok(rs) => {
                        let id = rs.rows.first().and_then(|r| r.first()).and_then(|c| c.as_str()).unwrap_or("").to_owned();
                        t.message = Some(format!("Job {id} started. It is in the jobs tab."));
                        cx.emit(JobDialogEvent::Started { database: db.clone() });
                    }
                    // A lost connection may have started the job anyway: never retried.
                    Err(e @ (saveslot_core::CoreError::SessionClosed | saveslot_core::CoreError::Connect { .. })) => {
                        t.message = Some(format!("The connection was lost while starting, so the job may have started: check the jobs tab. {}", scrub(&e.to_string())));
                        cx.emit(JobDialogEvent::Started { database: db.clone() });
                    }
                    Err(e) => t.message = Some(scrub(&crate::grid::error_text(&e))),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    #[cfg(test)]
    pub fn set_for_test(
        &mut self,
        which: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = match which {
            "uri" => &self.uri,
            "passphrase" => &self.passphrase,
            _ => &self.as_of,
        };
        let v = value.to_owned();
        e.update(cx, |s, cx| s.set_value(v, window, cx));
    }

    #[cfg(test)]
    pub fn run_for_test(&mut self, cx: &mut Context<Self>) {
        self.run(cx)
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl Render for CockroachJobDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.warning)
        };
        let prod = self.conns.read(cx).profile.color == EnvTag::Prod;
        let mut kinds = h_flex().gap_1();
        for (k, label) in [
            (Kind::Backup, "Back up"),
            (Kind::Restore, "Restore"),
            (Kind::Export, "Export"),
            (Kind::Import, "Import into"),
        ] {
            kinds = kinds.child(
                Button::new(SharedString::from(format!("job-kind-{label}")))
                    .small()
                    .ghost()
                    .selected(self.kind == k)
                    .label(label)
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.kind = k;
                        cx.notify();
                    })),
            );
        }
        let mut col = v_flex().gap_2().p_2().child(kinds);
        if matches!(self.kind, Kind::Backup | Kind::Restore) {
            let mut scopes = h_flex()
                .gap_1()
                .child(Label::new("Scope").text_color(muted));
            for (i, label) in ["This table", "Its database", "The cluster"]
                .into_iter()
                .enumerate()
            {
                scopes = scopes.child(
                    Button::new(SharedString::from(format!("job-scope-{i}")))
                        .small()
                        .ghost()
                        .selected(self.scope == i)
                        .label(label)
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.scope = i;
                            cx.notify();
                        })),
                );
            }
            col = col.child(scopes);
        }
        let field = |e: &Entity<InputState>| div().w_full().child(Input::new(e));
        if self.kind != Kind::Import {
            col = col.child(field(&self.uri));
        }
        match self.kind {
            Kind::Backup => {
                col = col
                    .child(field(&self.as_of))
                    .child(field(&self.passphrase))
                    .child(field(&self.kms))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                Checkbox::new("job-rev")
                                    .label("Revision history")
                                    .checked(self.revision_history)
                                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                                        t.revision_history = *v;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Checkbox::new("job-inc")
                                    .label("Add to the latest backup (incremental)")
                                    .checked(self.incremental)
                                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                                        t.incremental = *v;
                                        cx.notify();
                                    })),
                            ),
                    );
            }
            Kind::Restore => {
                let mut picker = h_flex().gap_1().flex_wrap().child(
                    Button::new("job-list-backups")
                        .small()
                        .label("List backups")
                        .on_click(cx.listener(|t, _, _, cx| t.list_backups(cx))),
                );
                for (i, b) in self.backups.iter().enumerate() {
                    let path = b.clone();
                    picker = picker.child(
                        Button::new(SharedString::from(format!("job-backup-{i}")))
                            .small()
                            .ghost()
                            .label(path.clone())
                            .on_click(cx.listener(move |t, _, window, cx| {
                                let p = path.clone();
                                t.backup_name.update(cx, |i, cx| i.set_value(p, window, cx));
                                cx.notify();
                            })),
                    );
                }
                col = col
                    .child(picker)
                    .child(field(&self.backup_name))
                    .child(field(&self.new_db))
                    .child(field(&self.passphrase))
                    .child(field(&self.kms))
                    .child(
                        Checkbox::new("job-fk")
                            .label("Skip missing foreign keys")
                            .checked(self.skip_fks)
                            .on_click(cx.listener(|t, v: &bool, _, cx| {
                                t.skip_fks = *v;
                                cx.notify();
                            })),
                    );
            }
            Kind::Export => {
                col = col.child(field(&self.query)).child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("job-csv")
                                .small()
                                .ghost()
                                .selected(self.export_format == ExportFormat::Csv)
                                .label("CSV")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.export_format = ExportFormat::Csv;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("job-parquet")
                                .small()
                                .ghost()
                                .selected(self.export_format == ExportFormat::Parquet)
                                .label("Parquet")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.export_format = ExportFormat::Parquet;
                                    cx.notify();
                                })),
                        ),
                );
            }
            Kind::Import => {
                col = col.child(field(&self.files)).child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("job-icsv")
                                .small()
                                .ghost()
                                .selected(self.import_format == ImportFormat::Csv)
                                .label("CSV")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.import_format = ImportFormat::Csv;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("job-avro")
                                .small()
                                .ghost()
                                .selected(self.import_format == ImportFormat::Avro)
                                .label("Avro")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.import_format = ImportFormat::Avro;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("job-delim")
                                .small()
                                .ghost()
                                .selected(self.import_format == ImportFormat::Delimited)
                                .label("Delimited")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.import_format = ImportFormat::Delimited;
                                    cx.notify();
                                })),
                        ),
                );
                col = col.child(
                    Label::new("The table is offline while the import runs.").text_color(warning),
                );
            }
        }
        let built = self.built(cx);
        col = col.child(Label::new("This statement will run (credentials are masked here and stay out of history and logs):").text_color(muted));
        col = col.child(match &built {
            Ok(b) => Label::new(b.shown.clone()),
            Err(e) => Label::new(e.clone()).text_color(danger),
        });
        if let Some(m) = &self.message {
            col = col.child(Label::new(m.clone()).text_color(muted));
        }
        let shown = built.as_ref().ok().map(|b| b.shown.clone());
        let (copy, console) = (shown.clone(), shown.clone());
        let database = self.table.database.clone();
        let mut footer = h_flex().gap_2().items_center();
        if prod {
            footer = footer.child(
                Checkbox::new("job-prod")
                    .label("I'm changing PROD")
                    .checked(self.confirmed)
                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                        t.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                Button::new("job-copy")
                    .small()
                    .label("Copy SQL")
                    .disabled(shown.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(s) = &copy {
                            cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                        }
                    }),
            )
            .child(
                Button::new("job-console")
                    .small()
                    .label("Open in console")
                    .disabled(shown.is_none())
                    .on_click(cx.listener(move |_, _, window, cx| {
                        if let Some(s) = &console {
                            cx.emit(JobDialogEvent::OpenInConsole {
                                database: database.clone(),
                                sql: s.clone(),
                            });
                            window.close_dialog(cx);
                        }
                    })),
            )
            .child(
                Button::new("job-run")
                    .small()
                    .primary()
                    .label("Start")
                    .disabled(built.is_err() || self.running || (prod && !self.confirmed))
                    .on_click(cx.listener(|t, _, _, cx| t.run(cx))),
            );
        col.child(footer)
    }
}

pub fn open_job_dialog(
    conns: Entity<ProfileConnections>,
    table: RelationRef,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<CockroachJobDialog> {
    let dialog = cx.new(|cx| CockroachJobDialog::new(conns, table, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Backup, restore, export, import")
            .width(px(760.))
            .child(d2.clone())
    });
    dialog
}
