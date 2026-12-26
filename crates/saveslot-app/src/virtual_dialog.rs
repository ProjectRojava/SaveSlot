//! Virtual keys and columns of one table (Phase 14p, ADR-069): what SaveSlot knows about it that
//! the database does not. Nothing here changes the database.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use saveslot_core::{VirtualColumn, VirtualForeignKey, VirtualSchema, validate_expression};
use saveslot_model::Body;

use crate::profile_connections::ProfileConnections;

pub struct VirtualDialog {
    conns: Entity<ProfileConnections>,
    database: String,
    schema: String,
    table: String,
    key_columns: Entity<InputState>,
    ref_table: Entity<InputState>,
    ref_columns: Entity<InputState>,
    name: Entity<InputState>,
    expression: Entity<InputState>,
    error: Option<String>,
}

fn names(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect()
}

impl VirtualDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        schema: String,
        table: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input =
            |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            conns,
            database,
            schema,
            table,
            key_columns: input("columns, e.g. customer_id"),
            ref_table: input("table, or schema.table"),
            ref_columns: input("its columns, e.g. id"),
            name: input("column name"),
            expression: input("expression, e.g. price * quantity"),
            error: None,
        }
    }

    fn declared(&self, cx: &gpui_kit::App) -> VirtualSchema {
        VirtualSchema::clone(&self.conns.read(cx).virtual_schema)
    }

    /// A table's column names in the loaded model: `None` when there is no such table, an empty
    /// list when its columns are not loaded.
    fn columns_of(&self, schema: &str, table: &str, cx: &gpui_kit::App) -> Option<Vec<String>> {
        let c = self.conns.read(cx);
        let model = c.models.get(&self.database)?.model.as_deref()?;
        let object = model
            .schema(schema)?
            .objects
            .iter()
            .find(|o| o.meta.kind.is_relation() && o.meta.name == table)?;
        let columns = match &object.body {
            Body::Table(t) => &t.columns,
            Body::View(v) => &v.columns,
            _ => return Some(Vec::new()),
        };
        Some(columns.iter().map(|c| c.name.clone()).collect())
    }

    fn missing(
        &self,
        schema: &str,
        table: &str,
        wanted: &[String],
        cx: &gpui_kit::App,
    ) -> Result<(), String> {
        let found = self
            .columns_of(schema, table, cx)
            .ok_or_else(|| format!("There is no table {schema}.{table}."))?;
        match wanted
            .iter()
            .find(|w| !found.is_empty() && !found.contains(w))
        {
            Some(c) => Err(format!("{schema}.{table} has no column {c}.")),
            None => Ok(()),
        }
    }

    fn save(&mut self, declared: VirtualSchema, cx: &mut Context<Self>) -> bool {
        let saved = self
            .conns
            .update(cx, |c, cx| c.set_virtual_schema(declared, cx));
        self.error = saved.err();
        cx.notify();
        self.error.is_none()
    }

    fn new_key(&self, cx: &gpui_kit::App) -> Result<VirtualForeignKey, String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let columns = names(&text(&self.key_columns));
        let ref_columns = names(&text(&self.ref_columns));
        if columns.is_empty() || columns.len() != ref_columns.len() {
            return Err("Give the same number of columns on both sides.".into());
        }
        let target = text(&self.ref_table);
        let (ref_schema, ref_table) = target
            .split_once('.')
            .unwrap_or((self.schema.as_str(), target.as_str()));
        if ref_table.is_empty() {
            return Err("Give the table the columns point at.".into());
        }
        self.missing(&self.schema, &self.table, &columns, cx)?;
        self.missing(ref_schema, ref_table, &ref_columns, cx)?;
        Ok(VirtualForeignKey {
            database: self.database.clone(),
            schema: self.schema.clone(),
            table: self.table.clone(),
            columns,
            ref_schema: ref_schema.to_owned(),
            ref_table: ref_table.to_owned(),
            ref_columns,
        })
    }

    fn add_key(&mut self, cx: &mut Context<Self>) {
        let mut declared = self.declared(cx);
        match self.new_key(cx) {
            Ok(key) if declared.foreign_keys.contains(&key) => {
                self.error = Some("That key is already declared.".into());
            }
            Ok(key) => {
                declared.foreign_keys.push(key);
                self.save(declared, cx);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn new_column(&self, cx: &gpui_kit::App) -> Result<VirtualColumn, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        let expression = self.expression.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Name the column.".into());
        }
        let taken = self
            .columns_of(&self.schema, &self.table, cx)
            .is_some_and(|c| c.contains(&name))
            || self
                .declared(cx)
                .columns_of(&self.database, &self.schema, &self.table)
                .iter()
                .any(|c| c.name == name);
        if taken {
            return Err(format!("There already is a column {name}."));
        }
        let engine = self.conns.read(cx).session.info().engine;
        validate_expression(engine, &expression)?;
        Ok(VirtualColumn {
            database: self.database.clone(),
            schema: self.schema.clone(),
            table: self.table.clone(),
            name,
            expression,
        })
    }

    fn add_column(&mut self, cx: &mut Context<Self>) {
        match self.new_column(cx) {
            Ok(column) => {
                let mut declared = self.declared(cx);
                declared.columns.push(column);
                self.save(declared, cx);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// The entries of this table, and of keys pointing at it, with a remove button each.
    fn entries(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let declared = self.declared(cx);
        let here = |schema: &str, table: &str| schema == self.schema && table == self.table;
        let mut list = v_flex().gap_1();
        for (i, k) in declared.foreign_keys.iter().enumerate() {
            let outgoing = here(&k.schema, &k.table);
            if k.database != self.database || !(outgoing || here(&k.ref_schema, &k.ref_table)) {
                continue;
            }
            let text = format!(
                "{}.{} ({}) → {}.{} ({})",
                k.schema,
                k.table,
                k.columns.join(", "),
                k.ref_schema,
                k.ref_table,
                k.ref_columns.join(", ")
            );
            list = list.child(
                h_flex()
                    .id(("virtual-key", i))
                    .gap_2()
                    .child(Label::new(text))
                    .child(
                        Button::new(("virtual-remove-key", i))
                            .xsmall()
                            .label("Remove")
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut declared = this.declared(cx);
                                if i < declared.foreign_keys.len() {
                                    declared.foreign_keys.remove(i);
                                    this.save(declared, cx);
                                }
                            })),
                    ),
            );
        }
        for (i, c) in declared.columns.iter().enumerate() {
            if c.database != self.database || !here(&c.schema, &c.table) {
                continue;
            }
            list = list.child(
                h_flex()
                    .id(("virtual-column", i))
                    .gap_2()
                    .child(Label::new(format!("{} = {}", c.name, c.expression)))
                    .child(
                        Button::new(("virtual-remove-column", i))
                            .xsmall()
                            .label("Remove")
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut declared = this.declared(cx);
                                if i < declared.columns.len() {
                                    declared.columns.remove(i);
                                    this.save(declared, cx);
                                }
                            })),
                    ),
            );
        }
        list
    }
}

impl Render for VirtualDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let declared = self.declared(cx);
        let mut problems = declared.problems(&self.database, |s, t| self.columns_of(s, t, cx));
        problems.extend(self.conns.read(cx).virtual_notice.clone());
        let field =
            |i: &Entity<InputState>, width: f32| div().w(px(width)).child(Input::new(i).small());
        let mut body = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(format!(
                "Virtual keys and columns of {}.{}. They exist only in SaveSlot.",
                self.schema, self.table
            )))
            .child(self.entries(cx));
        for (n, p) in problems.into_iter().enumerate() {
            body = body.child(
                Label::new(SharedString::from(p))
                    .id(("virtual-problem", n))
                    .text_color(theme.warning),
            );
        }
        body = body
            .child(Label::new("New virtual foreign key").text_color(theme.muted_foreground))
            .child(
                h_flex()
                    .gap_2()
                    .child(field(&self.key_columns, 170.))
                    .child("→")
                    .child(field(&self.ref_table, 170.))
                    .child(field(&self.ref_columns, 150.))
                    .child(
                        Button::new("virtual-add-key")
                            .small()
                            .label("Add key")
                            .on_click(cx.listener(|this, _, _, cx| this.add_key(cx))),
                    ),
            )
            .child(Label::new("New virtual column").text_color(theme.muted_foreground))
            .child(
                h_flex()
                    .gap_2()
                    .child(field(&self.name, 150.))
                    .child(field(&self.expression, 350.))
                    .child(
                        Button::new("virtual-add-column")
                            .small()
                            .label("Add column")
                            .on_click(cx.listener(|this, _, _, cx| this.add_column(cx))),
                    ),
            );
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(theme.danger));
        }
        let footer = h_flex().gap_2().child(div().flex_1()).child(
            Button::new("virtual-close")
                .small()
                .primary()
                .label("Close")
                .with_variant(crate::ui::destructive(cx))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );
        div()
            .id("virtual-dialog")
            .max_h(px(520.))
            .overflow_y_scroll()
            .child(body.child(footer))
    }
}

pub fn open_virtual_dialog(
    conns: Entity<ProfileConnections>,
    database: String,
    schema: String,
    table: String,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) -> Entity<VirtualDialog> {
    let dialog = cx.new(|cx| VirtualDialog::new(conns, database, schema, table, window, cx));
    let view = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title("Virtual keys and columns")
            .width(px(720.))
            .child(view.clone())
    });
    dialog
}

#[cfg(test)]
mod testing {
    use super::*;

    impl VirtualDialog {
        fn set(
            input: &Entity<InputState>,
            text: &str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let text = text.to_owned();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }

        /// The error shown after adding, if any.
        pub fn add_key_for_test(
            &mut self,
            columns: &str,
            table: &str,
            ref_columns: &str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Option<String> {
            Self::set(&self.key_columns.clone(), columns, window, cx);
            Self::set(&self.ref_table.clone(), table, window, cx);
            Self::set(&self.ref_columns.clone(), ref_columns, window, cx);
            self.error = None;
            self.add_key(cx);
            self.error.clone()
        }

        pub fn add_column_for_test(
            &mut self,
            name: &str,
            expression: &str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Option<String> {
            Self::set(&self.name.clone(), name, window, cx);
            Self::set(&self.expression.clone(), expression, window, cx);
            self.error = None;
            self.add_column(cx);
            self.error.clone()
        }
    }
}
