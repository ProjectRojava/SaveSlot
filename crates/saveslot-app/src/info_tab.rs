//! The "Info" sub-tab of a table tab: what the model knows (owner, comment, last introspected) plus
//! sizes and the row estimate, read from the server when the tab is shown.

use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::v_flex;
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Task, Window, div,
};
use saveslot_core::timing::ActionTag;
use saveslot_core::{RelationRef, dialect_for, format_age, format_size, group_digits};
use saveslot_model::RelationStats;

use crate::i18n::t;
use crate::profile_connections::ProfileConnections;
use crate::ui;

enum Stats {
    NotLoaded,
    Loading,
    Ready(RelationStats, Option<i64>),
    Failed(String),
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub struct InfoTab {
    object: RelationRef,
    conns: Entity<ProfileConnections>,
    stats: Stats,
    _task: Option<Task<()>>,
}

impl InfoTab {
    pub fn new(conns: Entity<ProfileConnections>, object: RelationRef) -> Self {
        Self {
            object,
            conns,
            stats: Stats::NotLoaded,
            _task: None,
        }
    }

    /// Read the sizes (again): they are never cached because every write changes them.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.stats = Stats::Loading;
        let weak = self.conns.downgrade();
        let o = self.object.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let tag = ActionTag::new(t!(
                "action-read-sizes",
                target = format!("{}.{}", o.schema, o.name)
            ));
            let res =
                ProfileConnections::relation_info(&weak, cx, &o.database, &o.schema, &o.name, &tag)
                    .await;
            this.update(cx, |t, cx| {
                t.stats = match res {
                    Ok((s, e)) => Stats::Ready(s, e),
                    Err(e) => Stats::Failed(crate::grid::error_text(&e)),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stats, Stats::NotLoaded) {
            self.reload(cx);
        }
    }

    /// The text lines of the tab, also used by tests.
    fn lines(&self, cx: &gpui_kit::App) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let c = self.conns.read(cx);
        let dialect = dialect_for(c.session.info().engine);
        if let Some(st) = c.models.get(&self.object.database)
            && let (Some(model), Some(index)) = (st.model.as_deref(), st.index.as_deref())
            && let Some(o) = index
                .find(model, dialect, &self.object.schema, &self.object.name)
                .into_iter()
                .find(|o| o.meta.kind.is_relation())
        {
            out.push(("Kind".into(), o.meta.kind.label().to_owned()));
            if let Some(owner) = &o.meta.owner {
                out.push(("Owner".into(), owner.clone()));
            }
            out.push((
                "Comment".into(),
                o.meta.comment.clone().unwrap_or_else(|| "none".into()),
            ));
            out.push((
                "Structure read".into(),
                format_age(unix_now().saturating_sub(o.meta.introspected_at)),
            ));
        }
        if let Stats::Ready(s, estimate) = &self.stats {
            let size = |b: Option<u64>| b.map_or("unknown".to_owned(), format_size);
            if let Some(e) = estimate {
                out.push(("Rows (estimate)".into(), group_digits(*e)));
            }
            out.push(("Total size".into(), size(s.total_bytes)));
            if s.table_bytes.is_some() {
                out.push(("Table size".into(), size(s.table_bytes)));
                out.push(("Index size".into(), size(s.index_bytes)));
            }
            if let Some(r) = s.ranges {
                out.push(("Ranges".into(), r.to_string()));
            }
        }
        out
    }

    #[cfg(test)]
    pub fn lines_for_test(&self, cx: &gpui_kit::App) -> Vec<(String, String)> {
        self.lines(cx)
    }
}

impl Render for InfoTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut col = v_flex().p_4().gap_2();
        for (i, (k, v)) in self.lines(cx).into_iter().enumerate() {
            col = col.child(
                gpui_kit::component::h_flex()
                    .id(("info-line", i))
                    .gap_4()
                    .child(
                        div()
                            .w(gpui_kit::px(140.))
                            .child(Label::new(k).text_color(muted)),
                    )
                    .child(Label::new(v)),
            );
        }
        match &self.stats {
            Stats::Loading | Stats::NotLoaded => {
                col = col.child(ui::loading_inline(t!("loading-sizes"), cx));
            }
            Stats::Failed(e) => {
                col = col.child(
                    Label::new(format!("Could not read the sizes: {e}"))
                        .text_color(cx.theme().danger),
                );
            }
            Stats::Ready(..) => {}
        }
        col
    }
}
