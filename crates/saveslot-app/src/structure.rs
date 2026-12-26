//! Structure and DDL views of a table: columns, keys, constraints, foreign keys, indexes,
//! partitions and the `CREATE` statement; foreign key targets open their tables.
//!
//! The views are read-only. "Modify table…" swaps the Structure view for the table form
//! (`table_dialog`, ADR-071), which lives outside the loaded description so that reloading it
//! never discards the user's edits.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FontWeight,
    Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::{
    CoreError, ForeignKeyDef, Generated, RelationKind, RelationRef, RowIdentity, TableDescription,
    format_bytes,
};

use crate::i18n::t;
use crate::profile_connections::ProfileConnections;
use crate::table_dialog::{Blocker, TableDialog, TableEditorEvent, TableTarget};
use crate::ui;

pub enum StructureEvent {
    /// Open (or focus) a table, e.g. a foreign key target.
    Open(RelationRef),
    /// "Open in new query tab".
    OpenQuery { database: String, sql: String },
    /// "Modify table…".
    Modify(RelationRef),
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
    /// Long sections the user expanded past their first rows.
    show_all: HashSet<&'static str>,
    ddl_editor: Option<Entity<EditorState>>,
    load_task: Option<Task<()>>,
    /// The table form, while the user is changing the table.
    editor: Option<(Entity<TableDialog>, Subscription)>,
    /// The action the next load belongs to (opening the table), if not one of its own.
    pending_action: Option<ActionTag>,
}

impl StructureTab {
    pub fn new(conns: Entity<ProfileConnections>, object: RelationRef) -> Self {
        Self {
            conns,
            object,
            mode: Mode::Structure,
            phase: Phase::Idle,
            collapsed: HashSet::new(),
            show_all: HashSet::new(),
            ddl_editor: None,
            load_task: None,
            editor: None,
            pending_action: None,
        }
    }

    /// Count the next load towards `tag`: the table being opened (ADR-080).
    pub fn adopt_action(&mut self, tag: ActionTag) {
        self.pending_action = Some(tag);
    }

    /// Show the table form in place of the structure. One already open is kept with its edits;
    /// the second value says whether a new one was made.
    pub fn start_edit(
        &mut self,
        blocker: Blocker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TableDialog>, bool) {
        self.mode = Mode::Structure;
        if let Some((editor, _)) = &self.editor {
            return (editor.clone(), false);
        }
        let target = TableTarget {
            database: self.object.database.clone(),
            schema: self.object.schema.clone(),
            table: Some(self.object.name.clone()),
        };
        let conns = self.conns.clone();
        let editor = cx.new(|cx| TableDialog::new(conns, target, window, cx).in_tab(blocker));
        let sub = cx.subscribe(&editor, |this, _, ev: &TableEditorEvent, cx| {
            this.editor = None;
            if matches!(ev, TableEditorEvent::Done { .. }) {
                this.reload(cx);
            }
            cx.notify();
        });
        self.editor = Some((editor.clone(), sub));
        cx.notify();
        (editor, true)
    }

    /// The table form holds edits that have not run.
    pub fn editing_dirty(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|(e, _)| e.read(cx).dirty())
    }

    #[cfg(test)]
    pub fn editor_for_test(&self) -> Option<Entity<TableDialog>> {
        self.editor.as_ref().map(|(e, _)| e.clone())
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
        let tag = self.pending_action.take().unwrap_or_else(|| {
            ActionTag::new(t!(
                "action-describe",
                target = format!("{}.{}", o.schema, o.name)
            ))
        });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let res = ProfileConnections::describe(
                &weak,
                cx,
                &o.database,
                &o.schema,
                &o.name,
                Some(&tag),
            )
            .await;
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
    /// SQL text (types, defaults, definitions): monospace.
    Code(String),
    /// A data type: monospace, tinted.
    Type(String),
    /// Coloured labels (key kinds, foreign key actions).
    Badges(Vec<(String, Hsla)>),
    /// A table that opens on click; `suffix` (its columns) is shown muted after it.
    Link {
        text: String,
        suffix: String,
        target: RelationRef,
    },
    /// A column name with its key markers.
    Column {
        name: String,
        pk: bool,
        fk: Option<String>,
        hidden: bool,
    },
    /// A right-aligned figure (sizes).
    Number(String),
}

/// A structure table's column: its title and a fixed width, or `None` for the rest of the row.
type Col = (&'static str, Option<f32>);

/// Rough width of one character at the table's text size. The font is proportional, so this
/// errs wide: a fitted column should not cut off its longest value.
const CHAR_W: f32 = 7.4;
const CELL_PAD: f32 = 20.;
/// Sections longer than this show their first `SHOW_FIRST` rows and a "Show all" button.
const LONG_SECTION: usize = 40;
const SHOW_FIRST: usize = 25;

/// A column width that fits the longest of `texts`, between `min` and `max`.
fn fit<'a>(texts: impl IntoIterator<Item = &'a str>, min: f32, max: f32) -> Option<f32> {
    let longest = texts
        .into_iter()
        .map(|t| t.chars().count())
        .max()
        .unwrap_or(0);
    Some((longest as f32 * CHAR_W + CELL_PAD).clamp(min, max))
}

/// `public.Users` reads as `Users` from a table in `public`.
fn short_name(own_schema: &str, schema: &str, table: &str) -> String {
    if schema == own_schema {
        table.to_owned()
    } else {
        format!("{schema}.{table}")
    }
}

/// The non-default actions of a foreign key, coloured by what they do to rows: deleting rows
/// with the parent is the one to notice, setting columns to NULL or a default comes next.
fn fk_actions(f: &ForeignKeyDef, cx: &App) -> Vec<(String, Hsla)> {
    let theme = cx.theme();
    let colour = |action: &str, delete: bool| match action {
        "CASCADE" if delete => theme.danger,
        "SET NULL" | "SET DEFAULT" => theme.warning,
        _ => theme.muted_foreground,
    };
    [
        ("UPDATE", &f.on_update, false),
        ("DELETE", &f.on_delete, true),
    ]
    .into_iter()
    .filter_map(|(on, action, delete)| {
        let action = action.to_uppercase();
        (action != "NO ACTION" && !action.is_empty())
            .then(|| (format!("ON {on} {action}"), colour(&action, delete)))
    })
    .collect()
}

impl StructureTab {
    /// A collapsible card holding a small read-only table.
    #[allow(clippy::too_many_arguments)]
    fn section(
        &self,
        key: &'static str,
        icon: IconName,
        title: &str,
        hint: Option<&str>,
        columns: &[Col],
        rows: Vec<Vec<Cell>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let collapsed = self.collapsed.contains(key);
        let total = rows.len();
        let header = h_flex()
            .id(key)
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .items_center()
            .cursor_pointer()
            .hover(|s| s.bg(theme.list_hover))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size_3()
                .text_color(theme.muted_foreground),
            )
            .child(Icon::new(icon).size_4().text_color(theme.muted_foreground))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .child(
                div()
                    .px(px(6.))
                    .rounded(ui::RADIUS)
                    .bg(theme.muted)
                    .text_size(ui::text::XS)
                    .text_color(theme.muted_foreground)
                    .child(total.to_string()),
            )
            .children(hint.map(|h| ui::caption(h.to_owned(), cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(key, cx)));
        let card = v_flex()
            .id(SharedString::from(format!("{key}-card")))
            .w_full()
            .border_1()
            .border_color(theme.border)
            .rounded(ui::RADIUS)
            .overflow_hidden()
            .child(header);
        if collapsed {
            return card.into_any_element();
        }
        if rows.is_empty() {
            return card
                .child(
                    div()
                        .px(ui::space::MD)
                        .py(ui::space::SM)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(ui::caption("None", cx)),
                )
                .into_any_element();
        }
        let sized = |d: gpui_kit::Div, w: Option<f32>| match w {
            Some(w) => d.w(px(w)).flex_shrink_0(),
            None => d.flex_1().min_w(px(120.)),
        };
        let head = h_flex()
            .px(ui::space::SM)
            .py(px(4.))
            .bg(theme.table_head)
            .border_t_1()
            .border_b_1()
            .border_color(theme.border)
            .children(columns.iter().map(|(name, w)| {
                sized(div().px(px(6.)), *w)
                    .text_size(ui::text::XS)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child((*name).to_owned())
            }));
        let show_all = self.show_all.contains(key) || total <= LONG_SECTION;
        let shown = if show_all { total } else { SHOW_FIRST };
        let mut body = v_flex().text_size(ui::text::MD).child(head);
        for (ri, row) in rows.into_iter().take(shown).enumerate() {
            let mut r = h_flex()
                .px(ui::space::SM)
                .py(px(4.))
                .items_center()
                .hover(|s| s.bg(theme.table_hover));
            if ri + 1 < shown {
                r = r.border_b_1().border_color(theme.table_row_border);
            }
            for (ci, cell) in row.into_iter().enumerate() {
                let id = SharedString::from(format!("{key}-{ri}-{ci}"));
                let el = self.cell(id, cell, cx);
                let w = columns.get(ci).and_then(|c| c.1);
                let mut d = sized(div().px(px(6.)).overflow_hidden(), w);
                // Fixed columns stay on one line and cut long values (hover shows them); the
                // last column wraps.
                if w.is_some() {
                    d = d.whitespace_nowrap().text_ellipsis();
                }
                r = r.child(d.child(el));
            }
            body = body.child(r);
        }
        if !show_all {
            body = body.child(
                h_flex()
                    .px(ui::space::MD)
                    .py(ui::space::XS)
                    .gap(ui::space::SM)
                    .items_center()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(ui::caption(format!("Showing {shown} of {total}"), cx))
                    .child(
                        Button::new(SharedString::from(format!("{key}-all")))
                            .xsmall()
                            .ghost()
                            .label(format!("Show all {total}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.show_all.insert(key);
                                cx.notify();
                            })),
                    ),
            );
        }
        card.child(body).into_any_element()
    }

    fn cell(&self, id: SharedString, cell: Cell, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let with_tip = |el: gpui_kit::Stateful<gpui_kit::Div>, tip: String| {
            el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        };
        match cell {
            Cell::Text(t) => with_tip(div().id(id).child(t.clone()), t).into_any_element(),
            Cell::Muted(t) => with_tip(
                div()
                    .id(id)
                    .text_color(theme.muted_foreground)
                    .child(t.clone()),
                t,
            )
            .into_any_element(),
            Cell::Code(t) => with_tip(
                div()
                    .id(id)
                    .font_family(mono)
                    .text_size(ui::text::SM)
                    .child(t.clone()),
                t,
            )
            .into_any_element(),
            Cell::Type(t) => with_tip(
                div()
                    .id(id)
                    .font_family(mono)
                    .text_size(ui::text::SM)
                    .text_color(theme.info)
                    .child(t.clone()),
                t,
            )
            .into_any_element(),
            Cell::Number(t) => div()
                .w_full()
                .text_right()
                .text_color(theme.muted_foreground)
                .child(t)
                .into_any_element(),
            Cell::Badges(b) => h_flex()
                .gap(ui::space::XS)
                .flex_wrap()
                .children(b.into_iter().map(|(t, c)| ui::badge(t, c, cx)))
                .into_any_element(),
            Cell::Link {
                text,
                suffix,
                target,
            } => {
                let tip = format!("Open {}.{}", target.schema, target.name);
                h_flex()
                    .id(id)
                    .gap(ui::space::XS)
                    .cursor_pointer()
                    .child(
                        div()
                            .text_color(theme.link)
                            .font_weight(FontWeight::MEDIUM)
                            .hover(|s| s.underline())
                            .child(text),
                    )
                    .child(div().text_color(theme.muted_foreground).child(suffix))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(StructureEvent::Open(target.clone()))
                        }),
                    )
                    .into_any_element()
            }
            Cell::Column {
                name,
                pk,
                fk,
                hidden,
            } => {
                let (warning, info) = (theme.warning, theme.info);
                let marker = |icon: IconName, colour: Hsla, n: &str, tip: String| {
                    div()
                        .id(SharedString::from(format!("{id}-{n}")))
                        .flex_shrink_0()
                        .child(Icon::new(icon).size_3p5().text_color(colour))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                };
                h_flex()
                    .gap(ui::space::XS)
                    .items_center()
                    .children(
                        pk.then(|| marker(IconName::KeyRound, warning, "pk", "Primary key".into())),
                    )
                    .children(fk.map(|to| {
                        marker(IconName::Link, info, "fk", format!("Foreign key to {to}"))
                    }))
                    .child(
                        with_tip(div().id(id.clone()).child(name.clone()), name)
                            .when(hidden, |d| d.text_color(theme.muted_foreground)),
                    )
                    .when(hidden, |d| {
                        d.child(ui::badge("hidden", theme.muted_foreground, cx))
                    })
                    .into_any_element()
            }
        }
    }

    /// The card at the top: what the relation is, whether it can be edited, and its counts.
    fn summary(&self, d: &TableDescription, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (identity, icon) = match &d.row_identity {
            RowIdentity::None { .. } => (theme.warning, IconName::Lock),
            _ => (theme.success, IconName::ShieldCheck),
        };
        let kind = match d.kind {
            RelationKind::View => "View",
            RelationKind::MaterializedView => "Materialized view",
            RelationKind::ForeignTable => "Foreign table",
            RelationKind::PartitionedTable => "Partitioned table",
            _ => "Table",
        };
        let stat = |n: usize, one: &str, many: &str| {
            h_flex()
                .gap(px(5.))
                .items_baseline()
                .child(
                    div()
                        .text_color(theme.foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(n.to_string()),
                )
                .child(if n == 1 {
                    one.to_owned()
                } else {
                    many.to_owned()
                })
        };
        let keys = d.primary_key.iter().count() + d.unique_keys.len() + d.checks.len();
        let mut stats = h_flex()
            .gap(ui::space::LG)
            .flex_wrap()
            .text_size(ui::text::SM)
            .text_color(theme.muted_foreground)
            .child(stat(d.columns.len(), "column", "columns"));
        if d.kind != RelationKind::View {
            stats = stats
                .child(stat(keys, "key or constraint", "keys and constraints"))
                .child(stat(d.foreign_keys.len(), "foreign key", "foreign keys"))
                .child(stat(
                    d.referenced_by.len(),
                    "table references it",
                    "references from other tables",
                ));
        }
        stats = stats.child(stat(d.indexes.len(), "index", "indexes"));
        v_flex()
            .gap(ui::space::SM)
            .p(ui::space::LG)
            .border_1()
            .border_color(theme.border)
            .rounded(ui::RADIUS)
            .bg(theme.table_head)
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(ui::text::XL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(d.object.name.clone()),
                    )
                    .child(ui::caption(d.object.schema.clone(), cx))
                    .child(ui::badge(kind, theme.muted_foreground, cx))
                    .child(div().flex_1())
                    .when(
                        matches!(d.kind, RelationKind::Table | RelationKind::PartitionedTable),
                        |row| {
                            row.child(
                                Button::new("modify-table")
                                    .small()
                                    .label("Modify table…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.emit(StructureEvent::Modify(this.object.clone()));
                                    })),
                            )
                        },
                    )
                    .child(
                        h_flex()
                            .gap(ui::space::XS)
                            .items_center()
                            .px(ui::space::SM)
                            .py(px(3.))
                            .rounded(ui::RADIUS)
                            .bg(crate::theme::tint(identity, 0.14, cx))
                            .text_color(identity)
                            .text_size(ui::text::SM)
                            .child(Icon::new(icon).size_3p5())
                            .child(d.row_identity.banner()),
                    ),
            )
            .children(
                d.comment
                    .clone()
                    .map(|c| div().text_color(theme.muted_foreground).child(c)),
            )
            .child(stats)
            .into_any_element()
    }

    fn structure(&mut self, d: &TableDescription, cx: &mut Context<Self>) -> AnyElement {
        let own_schema = d.object.schema.as_str();
        let target_of = |column: &str| {
            d.foreign_keys
                .iter()
                .find(|f| f.columns.iter().any(|c| c == column))
                .map(|f| format!("{}.{}", f.ref_schema, f.ref_table))
        };

        // Columns.
        let expr_of = |c: &saveslot_core::ColumnDef| match &c.generated {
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
        let exprs: Vec<String> = d.columns.iter().map(expr_of).collect();
        let (warning, muted) = (cx.theme().warning, cx.theme().muted_foreground);
        let cols = d
            .columns
            .iter()
            .zip(&exprs)
            .map(|(c, expr)| {
                vec![
                    Cell::Muted(c.ordinal.to_string()),
                    Cell::Column {
                        name: c.name.clone(),
                        pk: d.is_pk_column(&c.name),
                        fk: target_of(&c.name),
                        hidden: c.hidden,
                    },
                    Cell::Type(c.type_name.clone()),
                    Cell::Badges(if c.nullable {
                        Vec::new()
                    } else {
                        vec![("NOT NULL".into(), muted)]
                    }),
                    Cell::Code(expr.clone()),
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
        let name_w = fit(d.columns.iter().map(|c| c.name.as_str()), 120., 300.)
            // Room for the key markers and a "hidden" badge.
            .map(|w| w + 40.);
        let columns = self.section(
            "columns",
            IconName::Columns3,
            "Columns",
            None,
            &[
                ("#", Some(40.)),
                ("Name", name_w),
                (
                    "Type",
                    fit(d.columns.iter().map(|c| c.type_name.as_str()), 80., 280.),
                ),
                ("Nullable", Some(84.)),
                (
                    "Default / generated",
                    fit(exprs.iter().map(String::as_str), 150., 380.),
                ),
                ("Notes", None),
            ],
            cols,
            cx,
        );

        // Keys and constraints.
        let (info, primary) = (cx.theme().info, cx.theme().primary);
        let mut keys: Vec<Vec<Cell>> = Vec::new();
        let mut key_names: Vec<&str> = Vec::new();
        if let Some(pk) = &d.primary_key {
            keys.push(vec![
                Cell::Badges(vec![("PRIMARY KEY".into(), warning)]),
                Cell::Text(pk.name.clone()),
                Cell::Code(pk.definition.clone()),
            ]);
            key_names.push(&pk.name);
        }
        for u in &d.unique_keys {
            keys.push(vec![
                Cell::Badges(vec![("UNIQUE".into(), info)]),
                Cell::Text(u.name.clone()),
                Cell::Code(u.definition.clone()),
            ]);
            key_names.push(&u.name);
        }
        for c in &d.checks {
            keys.push(vec![
                Cell::Badges(vec![("CHECK".into(), primary)]),
                Cell::Text(c.name.clone()),
                Cell::Code(c.definition.clone()),
            ]);
            key_names.push(&c.name);
        }
        let keys = self.section(
            "keys",
            IconName::KeyRound,
            "Keys and constraints",
            None,
            &[
                ("Kind", Some(120.)),
                ("Name", fit(key_names, 120., 320.)),
                ("Definition", None),
            ],
            keys,
            cx,
        );

        // Foreign keys, both directions.
        let fk_cols = |f: &ForeignKeyDef| f.columns.join(", ");
        let out = d
            .foreign_keys
            .iter()
            .map(|f| {
                vec![
                    Cell::Code(fk_cols(f)),
                    Cell::Link {
                        text: short_name(own_schema, &f.ref_schema, &f.ref_table),
                        suffix: format!("({})", f.ref_columns.join(", ")),
                        target: self.target(&f.ref_schema, &f.ref_table),
                    },
                    Cell::Muted(f.name.clone()),
                    Cell::Badges(fk_actions(f, cx)),
                ]
            })
            .collect();
        let out_cols = d.foreign_keys.iter().map(fk_cols).collect::<Vec<_>>();
        let out_targets = d
            .foreign_keys
            .iter()
            .map(|f| {
                format!(
                    "{} ({})",
                    short_name(own_schema, &f.ref_schema, &f.ref_table),
                    f.ref_columns.join(", ")
                )
            })
            .collect::<Vec<_>>();
        let fks = self.section(
            "fk-out",
            IconName::ArrowUpRight,
            "Foreign keys",
            Some("columns here that point to other tables"),
            &[
                (
                    "Columns",
                    fit(out_cols.iter().map(String::as_str), 100., 260.),
                ),
                (
                    "References",
                    fit(out_targets.iter().map(String::as_str), 140., 340.),
                ),
                (
                    "Constraint",
                    fit(d.foreign_keys.iter().map(|f| f.name.as_str()), 120., 320.),
                ),
                ("Actions", None),
            ],
            out,
            cx,
        );
        let inc_cols =
            |f: &ForeignKeyDef| format!("{} → {}", f.columns.join(", "), f.ref_columns.join(", "));
        let inc = d
            .referenced_by
            .iter()
            .map(|f| {
                vec![
                    Cell::Link {
                        text: short_name(own_schema, &f.schema, &f.table),
                        suffix: String::new(),
                        target: self.target(&f.schema, &f.table),
                    },
                    Cell::Code(inc_cols(f)),
                    Cell::Muted(f.name.clone()),
                    Cell::Badges(fk_actions(f, cx)),
                ]
            })
            .collect();
        let inc_tables = d
            .referenced_by
            .iter()
            .map(|f| short_name(own_schema, &f.schema, &f.table))
            .collect::<Vec<_>>();
        let inc_col_text = d.referenced_by.iter().map(inc_cols).collect::<Vec<_>>();
        let fks_in = self.section(
            "fk-in",
            IconName::ArrowDownLeft,
            "Referenced by",
            Some("other tables whose columns point here"),
            &[
                (
                    "Table",
                    fit(inc_tables.iter().map(String::as_str), 120., 300.),
                ),
                (
                    "Their column → ours",
                    fit(inc_col_text.iter().map(String::as_str), 150., 300.),
                ),
                (
                    "Constraint",
                    fit(d.referenced_by.iter().map(|f| f.name.as_str()), 120., 320.),
                ),
                ("Actions", None),
            ],
            inc,
            cx,
        );

        // Indexes.
        let idx_cols = |i: &saveslot_core::IndexDef| {
            let mut cols = i.columns.join(", ");
            if !i.include.is_empty() {
                cols.push_str(&format!(" INCLUDE ({})", i.include.join(", ")));
            }
            cols
        };
        let idx = d
            .indexes
            .iter()
            .map(|i| {
                let mut badges = Vec::new();
                if i.primary {
                    badges.push(("PRIMARY".into(), warning));
                } else if i.unique {
                    badges.push(("UNIQUE".into(), info));
                }
                badges.push((i.method.to_uppercase(), muted));
                vec![
                    Cell::Text(i.name.clone()),
                    Cell::Code(idx_cols(i)),
                    Cell::Badges(badges),
                    Cell::Number(
                        i.size_bytes
                            .map(|b| format_bytes(b.max(0) as usize))
                            .unwrap_or_default(),
                    ),
                    Cell::Code(
                        i.predicate
                            .clone()
                            .map(|p| format!("WHERE {p}"))
                            .unwrap_or_default(),
                    ),
                ]
            })
            .collect();
        let idx_col_text = d.indexes.iter().map(idx_cols).collect::<Vec<_>>();
        let indexes = self.section(
            "indexes",
            IconName::ListTree,
            "Indexes",
            None,
            &[
                (
                    "Name",
                    fit(d.indexes.iter().map(|i| i.name.as_str()), 120., 320.),
                ),
                (
                    "Columns",
                    fit(idx_col_text.iter().map(String::as_str), 100., 320.),
                ),
                ("Kind", Some(150.)),
                ("Size", Some(80.)),
                ("Partial index condition", None),
            ],
            idx,
            cx,
        );

        let mut stack = v_flex()
            .w_full()
            .gap(ui::space::MD)
            .p(ui::space::LG)
            .child(self.summary(d, cx));
        if let Some(def) = &d.view_definition {
            let theme = cx.theme();
            stack = stack.child(
                v_flex()
                    .gap(ui::space::SM)
                    .p(ui::space::MD)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(ui::RADIUS)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Definition"))
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(ui::text::SM)
                            .child(def.clone()),
                    ),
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
                .map(|c| vec![Cell::Text(c.name.clone()), Cell::Code(c.bound.clone())])
                .collect();
            let hint = format!("PARTITION BY {}", p.key);
            let sec = self.section(
                "partitions",
                IconName::Layers,
                "Partitions",
                Some(&hint),
                &[
                    (
                        "Partition",
                        fit(p.children.iter().map(|c| c.name.as_str()), 140., 320.),
                    ),
                    ("Bound", None),
                ],
                rows,
                cx,
            );
            stack = stack.child(sec);
        }
        if let Some(p) = &d.partition_of {
            stack = stack.child(
                h_flex()
                    .gap(ui::space::SM)
                    .items_center()
                    .child(Icon::new(IconName::Layers).size_4())
                    .child(format!("Partition of {}.{}", p.schema, p.table))
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(ui::text::SM)
                            .text_color(cx.theme().muted_foreground)
                            .child(p.bound.clone()),
                    ),
            );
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
        // The form scrolls its own parts, so it is not put in the scrolling root.
        if self.mode == Mode::Structure
            && let Some((editor, _)) = &self.editor
        {
            return div().size_full().child(editor.clone()).into_any_element();
        }
        let root = div().id("structure").size_full().overflow_y_scroll();
        match &self.phase {
            Phase::Idle | Phase::Loading => root
                .child(ui::loading(t!("loading-structure"), cx))
                .into_any_element(),
            Phase::Failed(e) => root
                .child(ui::error_state(
                    t!("structure-load-failed"),
                    e.clone(),
                    Vec::new(),
                    cx,
                ))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitted_widths_follow_the_longest_value_within_their_bounds() {
        assert_eq!(fit(["id", "email"], 80., 300.), Some(80.));
        let long = "a".repeat(30);
        assert_eq!(
            fit(["id", long.as_str()], 80., 300.),
            Some(30. * CHAR_W + CELL_PAD)
        );
        assert_eq!(fit(["x".repeat(200).as_str()], 80., 300.), Some(300.));
        // Width counts characters, not bytes.
        assert_eq!(fit(["ééé"], 0., 300.), fit(["eee"], 0., 300.));
    }

    #[test]
    fn tables_in_the_same_schema_are_named_without_it() {
        assert_eq!(short_name("public", "public", "Department"), "Department");
        assert_eq!(
            short_name("public", "billing", "Invoice"),
            "billing.Invoice"
        );
    }
}
