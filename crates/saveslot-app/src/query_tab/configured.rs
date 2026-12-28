//! A run with the settings of a run configuration (ADR-101). They are set on the tab, where the
//! user sees them and where they stay, and the script then takes the way of every run: the
//! parameters, the guard rails, the transaction mode. Nothing here sends SQL.

use std::collections::BTreeMap;

use gpui_kit::{Context, Window};
use saveslot_core::EnvTag;
use saveslot_core::run_config::{Place, RunConfig, Script, SourceRef, run_mode, stops_on_error};
use uuid::Uuid;

use super::{QueryTab, Severity, UiNotice, notify};
use crate::i18n::t;
use crate::workspace_state;

/// The values a run brings along.
pub(super) struct Given {
    pub values: BTreeMap<String, Option<String>>,
    /// Text that is pasted into a statement is shown first: somebody else wrote it.
    pub show_text: bool,
}

impl QueryTab {
    /// What this tab runs with now. Its name, the data source and what becomes of a console's text
    /// are the main window's to say.
    pub fn as_configuration(&self, source: SourceRef, cx: &gpui_kit::App) -> RunConfig {
        let file = self.file().map(|f| f.path.clone());
        RunConfig {
            id: Uuid::new_v4(),
            name: String::new(),
            script: file.map_or(Script::Gone, Script::File),
            source,
            workspace: None,
            database: Some(self.database.clone()),
            schema: self.schema.clone().filter(|_| self.has_schemas(cx)),
            transactions: Some(self.tx_mode),
            stop_on_error: self.stop_on_error,
            values: self.last_values(cx),
        }
    }

    /// Run the whole script as `config` says. Refuses before anything is changed.
    pub fn run_configured(
        &mut self,
        config: &RunConfig,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run.is_some() || self.explaining {
            return self.refuse(t!("run-config-busy"), window, cx);
        }
        // Another console may share the session, and have ended the transaction or begun one.
        if let Some(s) = &self.session {
            self.tx = s.tx_status();
        }
        if self.tx_open() {
            return self.refuse(t!("run-config-open-transaction"), window, cx);
        }
        if self.refuse_elsewhere(window, cx) {
            return;
        }
        if let Some(schema) = &config.schema {
            let usable = self.has_schemas(cx) && self.choose_schema_sql(schema, cx).is_some();
            if !usable {
                let why = t!("run-config-no-schemas", schema = schema.clone());
                return self.refuse(why, window, cx);
            }
        }
        let statements = self.all_statements(cx);
        if statements.is_empty() {
            return notify(
                window,
                cx,
                UiNotice::new(Severity::Info, "Nothing to run", "Type a statement first."),
            );
        }

        let mapping = self.mapping(cx).unwrap_or_default();
        if let Some(database) = config.database.clone().or(mapping.database)
            && database != self.database
        {
            self.db_select
                .update(cx, |s, cx| s.set_selected_value(&database, window, cx));
            self.rebind(database.clone(), window, cx);
            if self.database != database {
                return;
            }
        }
        self.configured_schema = config.schema.clone();
        if let Some(schema) = self.mapped_schema(cx) {
            self.show_schema(schema, window, cx);
            // Also when it is the one shown: the last script may have chosen another.
            self.schema_unset = true;
        }
        let (mode, made_safer, stops) = {
            let profile = &self.conns.read(cx).profile;
            let tagged = profile.color == EnvTag::Prod;
            let tagged_there = workspace_state::current(cx)
                .is_some_and(|w| w.read(cx).tagged_production(profile.id));
            // Whose tag it is only counts for what somebody else chose.
            let production = tagged || config.transactions.is_some() && tagged_there;
            let (mode, made_safer) = run_mode(config.transactions, place, production);
            let stops = stops_on_error(config.stop_on_error, place, tagged || tagged_there);
            (mode, made_safer, stops)
        };
        self.tx_mode = mode;
        self.stop_on_error = stops;
        if stops != config.stop_on_error {
            self.log(false, t!("run-config-stops-on-production"));
        }
        if made_safer {
            self.log(false, t!("run-config-smart-on-production"));
        }
        self.given = Some(Given {
            values: config.values.clone(),
            show_text: place == Place::Workspace,
        });
        self.begin_run(statements, false, window, cx);
    }
}
