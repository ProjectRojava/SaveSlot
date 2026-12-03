//! Structure and DDL views of a table: columns, keys, constraints, foreign keys, indexes,
//! partitions and the `CREATE` statement. Read-only; foreign key targets open their tables.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use saveslot_core::{
    CoreError, Generated, RelationKind, RelationRef, RowIdentity, TableDescription, format_bytes,
};

use crate::profile_connections::ProfileConnections;

pub enum StructureEvent {
    /// Open (or focus) a table, e.g. a foreign key target.
    Open(RelationRef),
    /// "Open in new query tab".
    OpenQuery { database: String, sql: String },
}

impl EventEmitter<StructureEvent> for StructureTab {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Structure,
    Ddl,
}

enum Phase {
    Idle,
    Loading,
    Ready {
        desc: Arc<TableDescription>,
        ddl: Result<String, String>,
    },
    Failed(SharedString),
}

pub struct StructureTab {
    conns: Entity<ProfileConnections>,
    object: RelationRef,
    pub mode: Mode,
    phase: Phase,
    collapsed: HashSet<&'static str>,
    ddl_editor: Option<Entity<EditorState>>,
    load_task: Option<Task<()>>,
}

impl StructureTab {
    pub fn new(conns: Entity<ProfileConnections>, object: RelationRef) -> Self {
        Self {
            conns,
            object,
            mode: Mode::Structure,
            phase: Phase::Idle,
            collapsed: HashSet::new(),
            ddl_editor: None,
            load_task: None,
        }
    }

    /// Load once (and again after `reload`). Cheap: a handful of catalog queries on the metadata session.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        self.reload(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Loading;
        self.ddl_editor = None;
        let weak = self.conns.downgrade();
        let o = self.object.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let res =
                ProfileConnections::describe(&weak, cx, &o.database, &o.schema, &o.name).await;
            this.update(cx, |t, cx| t.finish(res, cx)).ok();
        }));
        cx.notify();
    }

    fn finish(
        &mut self,
        res: Result<(TableDescription, Result<String, CoreError>), CoreError>,
        cx: &mut Context<Self>,
    ) {
        self.load_task = None;
        match res {
            Ok((desc, ddl)) => {
                self.conns
                    .update(cx, |c, cx| c.record_row_identity(&desc, cx));
                self.phase = Phase::Ready {
                    desc: Arc::new(desc),
                    ddl: ddl.map_err(|e| crate::grid::error_text(&e)),
                };
            }
            Err(e) => self.phase = Phase::Failed(crate::grid::error_text(&e).into()),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn description(&self) -> Option<Arc<TableDescription>> {
        match &self.phase {
            Phase::Ready { desc, .. } => Some(desc.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn ddl_text(&self) -> Option<String> {
        match &self.phase {
            Phase::Ready { ddl: Ok(t), .. } => Some(t.clone()),
            _ => None,
        }
    }

    fn toggle(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    fn target(&self, schema: &str, table: &str) -> RelationRef {
        RelationRef {
            database: self.object.database.clone(),
            schema: schema.to_owned(),
            name: table.to_owned(),
            kind: RelationKind::Table,
        }
    }
}

/// One cell of a structure table.
enum Cell {
    Text(String),
    Muted(String),
    Tag(String),
    Link(String, RelationRef),
}

const W_NARROW: f32 = 60.;

impl StructureTab {
    fn header(
        &self,
        key: &'static str,
        title: &str,
        count: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.collapsed.contains(key);
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id(key)
            .gap_1()
            .px_2()
            .py_1()
            .cursor_pointer()
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size_3()
                .text_color(muted),
            )
            .child(Label::new(title.to_owned()))
            .children(count.map(|n| Label::new(format!("({n})")).text_color(muted)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(key, cx)))
            .into_any_element()
    }

    /// A collapsible section holding a small read-only table.
    fn section(
        &self,
        key: &'static str,
        title: &str,
        columns: &[(&str, f32)],
        rows: Vec<Vec<Cell>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let count = rows.len();
        let mut s = v_flex()
            .w_full()
            .child(self.header(key, title, Some(count), cx));
        if self.collapsed.contains(key) {
            return s.into_any_element();
        }
        if rows.is_empty() {
            return s
                .child(
                    div()
                        .px_6()
                        .pb_2()
                        .child(Label::new("None").text_color(muted)),
                )
                .into_any_element();
        }
        let widths: Vec<f32> = columns.iter().map(|c| c.1).collect();
        let head = h_flex().px_2().border_b_1().border_color(border).children(
            columns.iter().enumerate().map(|(i, (name, w))| {
                let d = div().px_1().child(
                    Label::new((*name).to_owned())
                        .text_color(muted)
                        .text_size(px(11.)),
                );
                if i + 1 == columns.len() {
                    d.flex_1()
                } else {
                    d.w(px(*w)).flex_shrink_0()
                }
            }),
        );
        let mut body = v_flex().child(head);
        for (ri, row) in rows.into_iter().enumerate() {
            let mut r = h_flex().px_2().py_px().items_start();
            for (ci, cell) in row.into_iter().enumerate() {
                let el: AnyElement = match cell {
                    Cell::Text(t) => div().child(t).into_any_element(),
                    Cell::Muted(t) => Label::new(t).text_color(muted).into_any_element(),
                    Cell::Tag(t) => div()
                        .px_1()
                        .rounded_sm()
                        .bg(cx.theme().muted)
                        .child(Label::new(t).text_size(px(10.)))
                        .into_any_element(),
                    Cell::Link(t, target) => div()
                        .id(SharedString::from(format!("{key}-link-{ri}-{ci}")))
                        .cursor_pointer()
                        .text_color(cx.theme().primary)
                        .child(t)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(StructureEvent::Open(target.clone()))
                        }))
                        .into_any_element(),
                };
                let w = widths.get(ci).copied().unwrap_or(W_NARROW);
                let cell = div().px_1().overflow_hidden().child(el);
                r = r.child(if ci + 1 == widths.len() {
                    cell.flex_1()
                } else {
                    cell.w(px(w)).flex_shrink_0()
                });
            }
            body = body.child(r);
        }
        s = s.child(div().px_4().pb_2().child(body));
        s.into_any_element()
    }

    fn structure(&mut self, d: &TableDescription, cx: &mut Context<Self>) -> AnyElement {
        let warn = cx.theme().warning;
        let ok = cx.theme().success;
        let (banner_color, icon) = match &d.row_identity {
            RowIdentity::None { .. } => (warn, IconName::Lock),
            _ => (ok, IconName::Check),
        };
        let banner = h_flex()
            .gap_2()
            .px_3()
            .py_2()
            .bg(banner_color.opacity(0.12))
            .child(Icon::new(icon).text_color(banner_color))
            .child(Label::new(d.row_identity.banner()))
            .into_any_element();

        // Columns.
        let cols = d
            .columns
            .iter()
            .map(|c| {
                let mut flags = String::new();
                if d.is_pk_column(&c.name) {
                    flags.push('🔑');
                }
                if d.is_fk_column(&c.name) {
                    flags.push('🔗');
                }
                let expr = match &c.generated {
                    Generated::None => c
                        .default
                        .clone()
                        .map(|e| format!("DEFAULT {e}"))
                        .unwrap_or_default(),
                    Generated::Stored(e) => format!("GENERATED ALWAYS AS ({e}) STORED"),
                    Generated::Virtual(e) => format!("GENERATED ALWAYS AS ({e}) VIRTUAL"),
                    Generated::IdentityAlways => "GENERATED ALWAYS AS IDENTITY".into(),
                    Generated::IdentityByDefault => "GENERATED BY DEFAULT AS IDENTITY".into(),
                };
                let name = if c.hidden {
                    Cell::Muted(format!("{} {}", flags, c.name))
                } else {
                    Cell::Text(format!("{} {}", flags, c.name).trim().to_owned())
                };
                vec![
                    Cell::Muted(c.ordinal.to_string()),
                    name,
                    Cell::Text(c.type_name.clone()),
                    if c.nullable {
                        Cell::Muted("null".into())
                    } else {
                        Cell::Text("NOT NULL".into())
                    },
                    if c.hidden {
                        Cell::Tag("hidden".into())
                    } else {
                        Cell::Text(String::new())
                    },
                    Cell::Text(expr),
                    Cell::Muted(
                        [
                            c.collation.clone().map(|x| format!("collate {x}")),
                            c.comment.clone(),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · "),
                    ),
                ]
            })
            .collect();
        let columns = self.section(
            "columns",
            "Columns",
            &[
                ("#", 34.),
                ("Name", 170.),
                ("Type", 150.),
                ("Null", 80.),
                ("", 60.),
                ("Default / generated", 280.),
                ("Notes", 100.),
            ],
            cols,
            cx,
        );

        // Keys and constraints.
        let mut keys: Vec<Vec<Cell>> = Vec::new();
        if let Some(pk) = &d.primary_key {
            keys.push(vec![
                Cell::Tag("PRIMARY KEY".into()),
                Cell::Text(pk.name.clone()),
                Cell::Text(pk.definition.clone()),
            ]);
        }
        for u in &d.unique_keys {
            keys.push(vec![
                Cell::Tag("UNIQUE".into()),
                Cell::Text(u.name.clone()),
                Cell::Text(u.definition.clone()),
            ]);
        }
        for c in &d.checks {
            keys.push(vec![
                Cell::Tag("CHECK".into()),
                Cell::Text(c.name.clone()),
                Cell::Text(c.definition.clone()),
            ]);
        }
        let keys = self.section(
            "keys",
            "Keys & constraints",
            &[("Kind", 110.), ("Name", 220.), ("Definition", 400.)],
            keys,
            cx,
        );

        // Foreign keys, both directions.
        let out = d
            .foreign_keys
            .iter()
            .map(|f| {
                vec![
                    Cell::Text(f.name.clone()),
                    Cell::Text(f.columns.join(", ")),
                    Cell::Link(
                        format!("{}.{}", f.ref_schema, f.ref_table),
                        self.target(&f.ref_schema, &f.ref_table),
                    ),
                    Cell::Text(f.ref_columns.join(", ")),
                    Cell::Muted(format!(
                        "update {} · delete {}",
                        f.on_update.to_lowercase(),
                        f.on_delete.to_lowercase()
                    )),
                ]
            })
            .collect();
        let fks = self.section(
            "fk-out",
            "Foreign keys (references)",
            &[
                ("Name", 200.),
                ("Columns", 140.),
                ("References", 200.),
                ("Columns", 140.),
                ("Actions", 200.),
            ],
            out,
            cx,
        );
        let inc = d
            .referenced_by
            .iter()
            .map(|f| {
                vec![
                    Cell::Text(f.name.clone()),
                    Cell::Link(
                        format!("{}.{}", f.schema, f.table),
                        self.target(&f.schema, &f.table),
                    ),
                    Cell::Text(f.columns.join(", ")),
                    Cell::Text(f.ref_columns.join(", ")),
                    Cell::Muted(format!(
                        "update {} · delete {}",
                        f.on_update.to_lowercase(),
                        f.on_delete.to_lowercase()
                    )),
                ]
            })
            .collect();
        let fks_in = self.section(
            "fk-in",
            "Referenced by",
            &[
                ("Name", 200.),
                ("Table", 200.),
                ("Columns", 140.),
                ("Our columns", 140.),
                ("Actions", 200.),
            ],
            inc,
            cx,
        );

        // Indexes.
        let idx = d
            .indexes
            .iter()
            .map(|i| {
                let mut cols = i.columns.join(", ");
                if !i.include.is_empty() {
                    cols.push_str(&format!("  include ({})", i.include.join(", ")));
                }
                vec![
                    Cell::Text(i.name.clone()),
                    Cell::Text(cols),
                    if i.primary {
                        Cell::Tag("primary".into())
                    } else if i.unique {
                        Cell::Tag("unique".into())
                    } else {
                        Cell::Text(String::new())
                    },
                    Cell::Muted(i.method.clone()),
                    Cell::Text(
                        i.predicate
                            .clone()
                            .map(|p| format!("WHERE {p}"))
                            .unwrap_or_default(),
                    ),
                    Cell::Muted(
                        i.size_bytes
                            .map(|b| format_bytes(b.max(0) as usize))
                            .unwrap_or_default(),
                    ),
                ]
            })
            .collect();
        let indexes = self.section(
            "indexes",
            "Indexes",
            &[
                ("Name", 200.),
                ("Columns", 240.),
                ("", 80.),
                ("Method", 70.),
                ("Predicate", 200.),
                ("Size", 80.),
            ],
            idx,
            cx,
        );

        let mut stack = v_flex().w_full().child(banner);
        if let Some(def) = &d.view_definition {
            stack = stack.child(
                div()
                    .px_3()
                    .py_2()
                    .child(Label::new("Definition"))
                    .child(div().pt_1().child(def.clone())),
            );
        }
        stack = stack.child(columns);
        if d.kind != RelationKind::View {
            stack = stack.child(keys).child(fks).child(fks_in);
        }
        stack = stack.child(indexes);
        if let Some(p) = &d.partition {
            let rows = p
                .children
                .iter()
                .map(|c| vec![Cell::Text(c.name.clone()), Cell::Muted(c.bound.clone())])
                .collect();
            let sec = self.section(
                "partitions",
                &format!("Partitions — PARTITION BY {}", p.key),
                &[("Partition", 220.), ("Bound", 500.)],
                rows,
                cx,
            );
            stack = stack.child(sec);
        }
        if let Some(p) = &d.partition_of {
            stack = stack.child(div().px_3().py_2().child(Label::new(format!(
                "Partition of {}.{} {}",
                p.schema, p.table, p.bound
            ))));
        }
        stack.into_any_element()
    }

    fn ddl_view(
        &mut self,
        d: &TableDescription,
        ddl: &Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = match ddl {
            Ok(t) => t.clone(),
            Err(e) => {
                return div()
                    .p_4()
                    .child(
                        Label::new(format!("Could not build the DDL: {e}"))
                            .text_color(cx.theme().danger),
                    )
                    .into_any_element();
            }
        };
        let editor = self
            .ddl_editor
            .get_or_insert_with(|| {
                let t = text.clone();
                cx.new(|cx| {
                    let mut e = EditorState::new(window, cx)
                        .language("sql")
                        .line_number(true);
                    e.set_value(t, window, cx);
                    e
                })
            })
            .clone();
        let (copy, open) = (text.clone(), text);
        let db = d.object.database.clone();
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("copy-ddl")
                            .small()
                            .label("Copy")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            })),
                    )
                    .child(
                        Button::new("ddl-query")
                            .small()
                            .label("Open in new query tab")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(StructureEvent::OpenQuery {
                                    database: db.clone(),
                                    sql: open.clone(),
                                });
                            })),
                    ),
            )
            .child(
                div().flex_1().child(
                    Editor::new(&editor)
                        .readonly(true)
                        .h(gpui_kit::relative(1.)),
                ),
            )
            .into_any_element()
    }
}

impl Render for StructureTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let root = div().id("structure").size_full().overflow_y_scroll();
        match &self.phase {
            Phase::Idle | Phase::Loading => root
                .child(
                    h_flex()
                        .gap_2()
                        .p_4()
                        .child(Spinner::new())
                        .child(Label::new("Reading the table definition…").text_color(muted)),
                )
                .into_any_element(),
            Phase::Failed(e) => root
                .child(
                    v_flex()
                        .p_4()
                        .gap_1()
                        .child(Label::new("Could not read the table definition").text_color(danger))
                        .child(Label::new(e.clone())),
                )
                .into_any_element(),
            Phase::Ready { desc, ddl } => {
                let (desc, ddl) = (desc.clone(), ddl.clone());
                match self.mode {
                    Mode::Structure => root.child(self.structure(&desc, cx)).into_any_element(),
                    Mode::Ddl => div()
                        .size_full()
                        .child(self.ddl_view(&desc, &ddl, window, cx))
                        .into_any_element(),
                }
            }
        }
    }
}
