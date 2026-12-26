//! Dependencies of one object: "Depends on" and "Used by" as trees, with a layered graph toggle
//! (EX-6). Read from the loaded model; nothing is queried.

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use saveslot_model::{DepDirection, DepRow};

use crate::profile_connections::ProfileConnections;
use crate::sidebar::ObjectRef;

/// How many levels of dependencies are followed.
const MAX_DEPTH: usize = 6;

pub struct DepsTab {
    conns: Entity<ProfileConnections>,
    object: ObjectRef,
    graph: bool,
    depends_on: Vec<DepRow>,
    used_by: Vec<DepRow>,
    /// The virtual keys from and to this object, in words.
    virtual_keys: Vec<String>,
    _sub: Subscription,
}

impl DepsTab {
    pub fn object(&self) -> &ObjectRef {
        &self.object
    }

    pub fn new(
        conns: Entity<ProfileConnections>,
        object: ObjectRef,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&conns, |this, _, cx| {
            this.recompute(cx);
            cx.notify();
        });
        let mut this = Self {
            conns,
            object,
            graph: false,
            depends_on: Vec::new(),
            used_by: Vec::new(),
            virtual_keys: Vec::new(),
            _sub: sub,
        };
        this.recompute(cx);
        this
    }

    pub fn is_for(&self, o: &ObjectRef) -> bool {
        self.object == *o
    }

    fn recompute(&mut self, cx: &gpui_kit::App) {
        let c = self.conns.read(cx);
        let o = &self.object;
        let mine = |schema: &str, table: &str| schema == o.schema && table == o.name;
        self.virtual_keys = c
            .virtual_schema
            .foreign_keys
            .iter()
            .filter(|k| k.database == o.database)
            .filter(|k| mine(&k.schema, &k.table) || mine(&k.ref_schema, &k.ref_table))
            .map(|k| {
                format!(
                    "{}.{} ({}) → {}.{} ({})  [virtual]",
                    k.schema,
                    k.table,
                    k.columns.join(", "),
                    k.ref_schema,
                    k.ref_table,
                    k.ref_columns.join(", ")
                )
            })
            .collect();
        let Some(st) = c.models.get(&self.object.database) else {
            return;
        };
        let (Some(model), Some(index)) = (st.model.as_deref(), st.index.as_deref()) else {
            return;
        };
        let rows =
            |dir| saveslot_model::dependency_rows(model, index, &self.object.id, dir, MAX_DEPTH);
        self.depends_on = rows(DepDirection::DependsOn);
        self.used_by = rows(DepDirection::UsedBy);
    }

    #[cfg(test)]
    pub fn labels_for_test(&self) -> (Vec<String>, Vec<String>) {
        let f = |v: &[DepRow]| v.iter().map(|r| r.label.clone()).collect();
        (f(&self.depends_on), f(&self.used_by))
    }

    fn list(&self, title: &str, rows: &[DepRow], cx: &Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let mut col = v_flex()
            .id(SharedString::from(title.to_owned()))
            .flex_1()
            .gap_1()
            .child(Label::new(title.to_owned()));
        if rows.is_empty() {
            col = col.child(Label::new("Nothing.").text_color(muted));
        }
        for (i, r) in rows.iter().enumerate() {
            let mut text = r.label.clone();
            if let Some(k) = r.kind {
                text.push_str(&format!("  ({})", k.label()));
            }
            if !r.edge.is_empty() {
                text.push_str(&format!("  [{}]", r.edge));
            }
            if r.cycle {
                text.push_str("  ↻ already shown above");
            }
            col = col.child(
                div()
                    .pl(px(r.depth as f32 * 16.))
                    .child(Label::new(text).id(("dep", i))),
            );
        }
        col
    }

    /// Layered view: one column per level, "Depends on" to the left of the object, "Used by" to
    /// the right.
    fn graph(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let border = cx.theme().border;
        let accent = cx.theme().accent;
        let column = |title: String, labels: Vec<String>, highlight: bool| {
            let mut c = v_flex()
                .id(SharedString::from(title.clone()))
                .gap_1()
                .w(px(190.))
                .child(Label::new(title));
            for l in labels {
                let mut chip = div()
                    .p_1()
                    .border_1()
                    .border_color(border)
                    .child(crate::ui::named_label(l));
                if highlight {
                    chip = chip.bg(accent);
                }
                c = c.child(chip);
            }
            c
        };
        let levels = |rows: &[DepRow]| -> Vec<Vec<String>> {
            let max = rows.iter().map(|r| r.depth + 1).max().unwrap_or(0);
            (0..max)
                .map(|d| {
                    let mut v: Vec<String> = rows
                        .iter()
                        .filter(|r| r.depth == d)
                        .map(|r| r.label.clone())
                        .collect();
                    v.sort();
                    v.dedup();
                    v
                })
                .collect()
        };
        let mut row = h_flex().gap_3().items_start();
        for (i, l) in levels(&self.depends_on).into_iter().enumerate().rev() {
            row = row.child(column(format!("Depends on, level {}", i + 1), l, false));
        }
        row = row.child(column(
            "Object".into(),
            vec![format!("{}.{}", self.object.schema, self.object.name)],
            true,
        ));
        for (i, l) in levels(&self.used_by).into_iter().enumerate() {
            row = row.child(column(format!("Used by, level {}", i + 1), l, false));
        }
        div().id("deps-graph").overflow_scroll().child(row)
    }
}

impl Render for DepsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.graph;
        let header = h_flex()
            .gap_2()
            .child(Label::new(format!(
                "Dependencies of {}.{}",
                self.object.schema, self.object.name
            )))
            .child(div().flex_1())
            .child(
                selected(Button::new("deps-list").small().label("List"), !graph).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.graph = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                selected(
                    Button::new("deps-graph-toggle").small().label("Graph"),
                    graph,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.graph = true;
                    cx.notify();
                })),
            );
        let body = if graph {
            self.graph(cx).into_any_element()
        } else {
            h_flex()
                .gap_4()
                .items_start()
                .child(self.list("Depends on", &self.depends_on, cx))
                .child(self.list("Used by", &self.used_by, cx))
                .into_any_element()
        };
        let mut declared = v_flex().gap_1();
        if !self.virtual_keys.is_empty() {
            declared = declared.child(Label::new("Virtual keys (only in SaveSlot)"));
            for (i, k) in self.virtual_keys.iter().enumerate() {
                declared = declared.child(
                    Label::new(k.clone())
                        .id(("virtual-key", i))
                        .text_color(cx.theme().muted_foreground),
                );
            }
        }
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(header)
            .child(body)
            .child(declared)
    }
}

fn selected(b: Button, on: bool) -> Button {
    b.ghost().selected(on)
}
