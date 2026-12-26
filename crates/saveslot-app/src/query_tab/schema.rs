//! The console's schema selector (Phase 11l): choosing a schema runs `SET search_path` on the
//! console's session and tells the analysis, so unqualified names resolve the way the server will.
//! Engines without schemas (`Capabilities::SCHEMAS`) do not show it.

use saveslot_core::Capabilities;

use super::*;

impl QueryTab {
    pub(super) fn has_schemas(&self, cx: &gpui_kit::App) -> bool {
        self.conns
            .read(cx)
            .session
            .info()
            .capabilities
            .contains(Capabilities::SCHEMAS)
    }

    /// Offer the schemas of the loaded model.
    pub(super) fn refresh_schema_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .current_model(cx)
            .map(|m| m.schemas.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default();
        if names == self.schema_names {
            return;
        }
        self.schema_names = names.clone();
        let selected = self.schema.clone();
        self.schema_select.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            if let Some(name) = &selected {
                s.set_selected_value(name, window, cx);
            }
        });
    }

    /// Make `schema` the first place unqualified names are looked up, for this console's session.
    pub fn set_schema(&mut self, schema: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.run.is_some() || !self.has_schemas(cx) {
            return;
        }
        let Ok(quoted) = saveslot_core::sql::quote_ident(&schema) else {
            return;
        };
        self.configured_schema = None;
        self.schema = Some(schema.clone());
        self.language.set_search_path(vec![schema]);
        self.schedule_analysis(cx);
        // Without a server the names' meaning is all there is to change.
        if !self.conns.read(cx).runs_statements() {
            return;
        }
        self.run_statements(
            vec![(format!("SET search_path TO {quoted}"), 0)],
            window,
            cx,
        );
    }
}
