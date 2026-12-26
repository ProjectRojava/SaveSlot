//! The review dialog: what is about to be written, as a before → after diff and as SQL.

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use saveslot_core::{CellInput, ChangeSet, EditPlan, TableDescription};

pub enum ReviewEvent {
    Apply,
}

impl EventEmitter<ReviewEvent> for ReviewDialog {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeLine {
    pub kind: &'static str,
    pub target: String,
    /// `column: before → after` (updates), `column = value` (inserts), originals (deletes).
    pub details: Vec<String>,
}

fn show(v: &Option<String>) -> String {
    match v {
        Some(s) if s.chars().count() > 60 => {
            format!("'{}…'", s.chars().take(60).collect::<String>())
        }
        Some(s) => format!("'{s}'"),
        None => "NULL".to_owned(),
    }
}

fn show_input(i: &CellInput) -> String {
    match i {
        CellInput::Value(v) => show(&Some(v.clone())),
        CellInput::Null => "NULL".into(),
        CellInput::Default => "DEFAULT".into(),
    }
}

/// The "Changes" tab content: grouped by type (deletes, updates, inserts), each with the row identity.
pub fn describe_changes(desc: &TableDescription, cs: &ChangeSet) -> Vec<ChangeLine> {
    let ids = desc.row_identity.columns().unwrap_or(&[]).to_vec();
    let ident = |k: &saveslot_core::RowKey| {
        ids.iter()
            .zip(&k.0)
            .map(|(c, v)| format!("{c} = {v}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = Vec::new();
    for (k, d) in cs.deletes() {
        let mut details: Vec<String> = d
            .originals
            .iter()
            .filter(|(c, _)| !ids.contains(c))
            .take(6)
            .map(|(c, v)| format!("{c}: {}", show(v)))
            .collect();
        if d.originals.len() > 7 {
            details.push("…".into());
        }
        out.push(ChangeLine {
            kind: "Delete",
            target: ident(k),
            details,
        });
    }
    for (k, u) in cs.updates() {
        let details = u
            .set
            .iter()
            .map(|(c, new)| format!("{c}: {} → {}", show(&u.original[c]), show_input(new)))
            .collect();
        out.push(ChangeLine {
            kind: "Update",
            target: ident(k),
            details,
        });
    }
    for (_, row) in cs.inserts() {
        let details = row
            .values
            .iter()
            .map(|(c, v)| format!("{c} = {}", show_input(v)))
            .collect();
        out.push(ChangeLine {
            kind: "Insert",
            target: "new row".into(),
            details,
        });
    }
    out
}

/// The "SQL" tab: parameterised statements with their parameter values.
pub fn sql_text(plan: &EditPlan) -> String {
    let mut s = String::new();
    for (i, st) in plan.statements.iter().enumerate() {
        s.push_str(&format!(
            "-- {} of {}\n{};\n",
            i + 1,
            plan.statements.len(),
            st.sql
        ));
        for (n, p) in st.params.iter().enumerate() {
            s.push_str(&format!("--   ${} = {}\n", n + 1, show(p)));
        }
        s.push('\n');
    }
    s
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Changes,
    Sql,
}

pub struct ReviewDialog {
    lines: Vec<ChangeLine>,
    sql: Entity<EditorState>,
    script: String,
    tab: Tab,
    /// Production-tagged profile: Apply needs the checkbox.
    needs_confirm: bool,
    confirmed: bool,
    count: usize,
}

impl ReviewDialog {
    pub fn new(
        desc: &TableDescription,
        cs: &ChangeSet,
        plan: &EditPlan,
        prod: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = sql_text(plan);
        let sql = cx.new(|cx| {
            let mut e = EditorState::new(window, cx)
                .language("sql")
                .line_number(true);
            e.set_value(text, window, cx);
            e
        });
        Self {
            lines: describe_changes(desc, cs),
            sql,
            script: plan.to_literal_script(),
            tab: Tab::Changes,
            needs_confirm: prod,
            confirmed: false,
            count: cs.len(),
        }
    }

    pub fn can_apply(&self) -> bool {
        !self.needs_confirm || self.confirmed
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self, v: bool) {
        self.confirmed = v;
    }

    #[cfg(test)]
    pub fn script(&self) -> &str {
        &self.script
    }
}

impl Render for ReviewDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (warn, ok, danger) = (cx.theme().warning, cx.theme().success, cx.theme().danger);
        let tab_btn =
            |id: &'static str, label: &'static str, t: Tab, cur: Tab, cx: &mut Context<Self>| {
                let b = Button::new(id).small().label(label);
                let b = b.ghost().selected(t == cur);
                b.on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = t;
                    cx.notify();
                }))
            };
        let body: gpui_kit::AnyElement = match self.tab {
            Tab::Changes => v_flex()
                .id("review-changes")
                .overflow_y_scroll()
                .max_h(px(360.))
                .gap_2()
                .children(self.lines.iter().enumerate().map(|(i, l)| {
                    let color = match l.kind {
                        "Delete" => danger,
                        "Insert" => ok,
                        _ => warn,
                    };
                    v_flex()
                        .id(("review-line", i))
                        .gap_px()
                        .p_2()
                        .border_l_2()
                        .border_color(color)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Label::new(l.kind).text_color(color))
                                .child(Label::new(l.target.clone())),
                        )
                        .children(l.details.iter().enumerate().map(|(n, d)| {
                            Label::new(d.clone())
                                .id(("review-detail", n))
                                .text_color(muted)
                                .text_size(px(12.))
                        }))
                }))
                .into_any_element(),
            Tab::Sql => div()
                .h(px(320.))
                .child(
                    Editor::new(&self.sql)
                        .readonly(true)
                        .h(gpui_kit::relative(1.)),
                )
                .into_any_element(),
        };
        let script = self.script.clone();
        let mut footer = h_flex().gap_2().items_center();
        if self.needs_confirm {
            footer = footer.child(
                Checkbox::new("confirm-prod")
                    .label("I'm changing data in PROD")
                    .checked(self.confirmed)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                Button::new("copy-script")
                    .small()
                    .label("Copy as script")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(script.clone()));
                    }),
            )
            .child(
                Button::new("review-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("review-apply")
                    .small()
                    .primary()
                    .label(format!(
                        "Apply {} change{}",
                        self.count,
                        if self.count == 1 { "" } else { "s" }
                    ))
                    .disabled(!self.can_apply())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.can_apply() {
                            cx.emit(ReviewEvent::Apply);
                        }
                    })),
            );
        v_flex()
            .gap_2()
            .w_full()
            .child(
                h_flex()
                    .gap_1()
                    .child(tab_btn(
                        "tab-changes",
                        "Changes",
                        Tab::Changes,
                        self.tab,
                        cx,
                    ))
                    .child(tab_btn("tab-sql", "SQL", Tab::Sql, self.tab, cx)),
            )
            .child(body)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use saveslot_core::{
        ChangeSet, ColumnDef, Generated, KeyDef, ObjectRef, RelationKind, RowIdentity, RowKey,
    };

    use super::*;

    fn desc() -> TableDescription {
        let col = |n: &str| ColumnDef {
            ordinal: 1,
            name: n.into(),
            type_name: "text".into(),
            type_oid: 25,
            nullable: true,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        };
        TableDescription {
            object: ObjectRef {
                database: "d".into(),
                schema: "public".into(),
                name: "t".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![col("id"), col("name")],
            primary_key: Some(KeyDef {
                name: "pk".into(),
                columns: vec!["id".into()],
                definition: String::new(),
            }),
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: RowIdentity::PrimaryKey(vec!["id".into()]),
        }
    }

    #[test]
    fn the_changes_tab_lists_deletes_updates_inserts_with_diffs() {
        let mut cs = ChangeSet::new();
        let k = |v: &str| RowKey(vec![v.into()]);
        cs.set_cell(
            &k("1"),
            "name",
            Some("Ann".into()),
            CellInput::Value("Bob".into()),
        )
        .unwrap();
        cs.set_cell(&k("2"), "name", None, CellInput::Null).ok();
        cs.mark_delete(
            &k("3"),
            BTreeMap::from([("name".to_owned(), Some("x".to_owned()))]),
        );
        let r = cs.add_row();
        cs.set_new_cell(r, "name", Some(CellInput::Value("N".into())))
            .unwrap();
        let lines = describe_changes(&desc(), &cs);
        assert_eq!(
            lines.iter().map(|l| l.kind).collect::<Vec<_>>(),
            ["Delete", "Update", "Insert"]
        );
        assert_eq!(
            lines[0],
            ChangeLine {
                kind: "Delete",
                target: "id = 3".into(),
                details: vec!["name: 'x'".into()]
            }
        );
        assert_eq!(lines[1].details, ["name: 'Ann' → 'Bob'"]);
        assert_eq!(lines[2].details, ["name = 'N'"]);
    }

    #[test]
    fn sql_tab_shows_statements_and_parameters() {
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &RowKey(vec!["1".into()]),
            "name",
            Some("Ann".into()),
            CellInput::Value("B'ob".into()),
        )
        .unwrap();
        let plan =
            saveslot_core::plan(&desc(), &cs, saveslot_core::PlanOptions::default()).unwrap();
        let t = sql_text(&plan);
        assert!(
            t.starts_with("-- 1 of 1\nUPDATE \"public\".\"t\" SET"),
            "{t}"
        );
        assert!(t.contains("--   $1 = 'B'ob'") && t.contains("--   $3 = 'Ann'"));
    }
}
