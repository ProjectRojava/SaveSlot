//! Columns, display formats, "Copy as" and find in the data tab (Phase 12i, ADR-043): the column
//! chooser (show/hide, frozen columns), the per-column format dialog, the find bar, and saving the
//! layout per table in `saveslot.db`. Reordering is the grid's own header drag; this module only
//! saves the result.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use saveslot_core::column_format::valid_pattern;
use saveslot_core::extract::{CopyAs, ExtractColumn, ExtractInput, literal_class};
use saveslot_core::filter::search_filter;
use saveslot_core::keymap::Area;
use saveslot_core::{
    BinaryDisplay, BoolDisplay, ColumnFormat, ColumnLayout, TypeClass, ZoneDisplay, dialect_for,
};
use saveslot_store::ColumnLayouts;

use super::DataTab;

/// Columns and rows handed to a template.
type TemplateRows = (
    Vec<saveslot_core::ColumnMeta>,
    Vec<Vec<saveslot_core::Cell>>,
);
use crate::actions::{CloseFind, FindNext, FindPrevious};
use crate::i18n::t;
use crate::keymap::{CTX_FIND_BAR, with_keys};
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::ui;

/// The open find bar.
pub(super) struct FindBar {
    pub(super) input: Entity<InputState>,
    _sub: Subscription,
}

impl DataTab {
    // ---- layout ----------------------------------------------------------------------------------

    /// Change the column layout, show it and save it for this table.
    pub fn update_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ColumnLayout),
    ) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let mut layout = table.read(cx).delegate().layout.clone();
        f(&mut layout);
        table.update(cx, |t, cx| {
            t.delegate_mut().set_layout(layout, cx);
            t.refresh(cx);
        });
        self.save_layout(window, cx);
        cx.notify();
    }

    /// Save the grid's layout (after any change, including a header drag).
    pub(super) fn save_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table() else {
            return;
        };
        let layout = table.read(cx).delegate().layout.clone();
        let store = ColumnLayouts::new(cx.global::<AppState>().db.clone());
        if let Err(e) = store.put(&self.key, &layout) {
            tracing::warn!(error = %e, "could not save the column layout");
            notify(
                window,
                cx,
                Notice::new(
                    Severity::Warning,
                    t!("columns-title"),
                    t!("columns-not-saved", reason = e.to_string()),
                ),
            );
        }
    }

    /// The focused column's name.
    fn focused_column(&self, cx: &App) -> Option<(usize, String)> {
        let d = self.table()?.read(cx).delegate();
        let (_, col) = d.focus.or(d.anchor)?;
        Some((col, d.column_name(col)?.to_owned()))
    }

    pub fn freeze_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((col, _)) = self.focused_column(cx) {
            self.update_layout(window, cx, |l| l.frozen = col + 1);
        }
    }

    pub fn unfreeze_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_layout(window, cx, |l| l.frozen = 0);
    }

    pub fn hide_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self
            .table()
            .map_or(0, |t| t.read(cx).delegate().shown_len());
        if let Some((_, name)) = self.focused_column(cx)
            && shown > 1
        {
            self.update_layout(window, cx, |l| l.set_hidden(&name, true));
        }
    }

    pub fn set_column_format(
        &mut self,
        column: &str,
        format: ColumnFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_layout(window, cx, |l| l.set_format(column, format));
    }

    pub fn choose_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table().is_none() {
            return;
        }
        let tab = cx.entity();
        let dialog = cx.new(|_| ColumnsDialog { tab });
        window.open_dialog(cx, move |d, _, _| {
            d.title(t!("columns-title"))
                .width(px(380.))
                .child(dialog.clone())
        });
    }

    pub fn format_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((col, name)) = self.focused_column(cx) else {
            return;
        };
        let Some(table) = self.table() else {
            return;
        };
        let d = table.read(cx).delegate();
        let class = d.column_class(col);
        let format = d.column_format(col).cloned().unwrap_or_default();
        if !matches!(
            class,
            TypeClass::Number | TypeClass::Timestamp | TypeClass::Bytea | TypeClass::Bool
        ) {
            notify(
                window,
                cx,
                Notice::new(
                    Severity::Info,
                    t!("format-title", column = name.clone()),
                    t!("format-none-for-type"),
                ),
            );
            return;
        }
        let tab = cx.entity();
        let title = t!("format-title", column = name.clone());
        let dialog = cx.new(|cx| FormatDialog::new(tab, name, class, format, window, cx));
        #[cfg(test)]
        {
            self.format_dialog = Some(dialog.clone());
        }
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).width(px(420.)).child(dialog.clone())
        });
    }

    #[cfg(test)]
    pub fn format_dialog_for_test(&self) -> Option<Entity<FormatDialog>> {
        self.format_dialog.clone()
    }

    // ---- copy as ---------------------------------------------------------------------------------

    /// Text for the clipboard in `format`, or a message why it is not available.
    pub fn copy_text(&self, format: CopyAs, cx: &App) -> Result<String, String> {
        let t = self.table().ok_or(t!("copy-loading"))?.read(cx);
        let d = t.delegate();
        let range = self.selection(cx).ok_or(t!("copy-select-first"))?;
        let mut rows = d
            .values(range)
            .map_err(|r| t!("copy-row-not-loaded", row = r + 1))?;
        // SQL about the table must not name a column the table does not have.
        let writes_sql = matches!(
            format,
            CopyAs::SqlInsert | CopyAs::SqlUpdate | CopyAs::SqlUpsert | CopyAs::SqlWhere
        );
        let kept: Vec<bool> = range
            .col_range()
            .map(|c| !(writes_sql && d.is_virtual_col(c)))
            .collect();
        if !kept.contains(&true) {
            return Err(t!("copy-only-virtual"));
        }
        for row in &mut rows {
            let mut at = kept.iter();
            row.retain(|_| at.next() == Some(&true));
        }
        let columns: Vec<ExtractColumn> = range
            .col_range()
            .zip(&kept)
            .filter(|(_, keep)| **keep)
            .map(|(c, _)| ExtractColumn {
                name: d.column_name(c).unwrap_or_default().to_owned(),
                class: match d.column_meta(c) {
                    Some(m) if writes_sql => literal_class(dialect_for(d.engine()), &m.type_name),
                    _ => d.column_class(c),
                },
            })
            .collect();
        let identity = d.extract_identity(range);
        let dialect = dialect_for(d.engine());
        let table = self.object.qualified(dialect);
        format
            .extractor()
            .extract(&ExtractInput {
                columns: &columns,
                rows: &rows,
                table: Some(&table),
                identity: identity.as_ref(),
                dialect,
            })
            .map_err(|e| t!("copy-not-available", reason = e.to_string()))
    }

    /// The selection (or, for a single cell, the first loaded rows) as columns and cells, for
    /// templates; the flag says whether it was a selection.
    fn template_input(&self, cx: &App) -> Result<(TemplateRows, bool), String> {
        let t = self.table().ok_or(t!("copy-loading"))?.read(cx);
        let d = t.delegate();
        let selected = self.selection(cx).filter(|r| r.cell_count() > 1);
        let range = match selected {
            Some(r) => r,
            None => {
                let rows = d.loaded_end().min(crate::template_tab::SAMPLE_ROWS);
                if rows == 0 || d.shown_len() == 0 {
                    return Err(t!("copy-select-first"));
                }
                saveslot_core::CellRange {
                    rows: (0, rows - 1),
                    cols: (0, d.shown_len() - 1),
                }
            }
        };
        let values = match d.values(range) {
            Ok(v) => v,
            // A sample stops at the first row not loaded; a selection must be complete.
            Err(r) if selected.is_none() && r > range.rows.0 => d
                .values(saveslot_core::CellRange {
                    rows: (range.rows.0, r - 1),
                    ..range
                })
                .map_err(|r| t!("copy-row-not-loaded", row = r + 1))?,
            Err(r) => return Err(t!("copy-row-not-loaded", row = r + 1)),
        };
        // A template may write SQL about the table, so virtual columns are left out.
        let kept: Vec<bool> = range.col_range().map(|c| !d.is_virtual_col(c)).collect();
        if !kept.contains(&true) {
            return Err(t!("copy-only-virtual"));
        }
        let values: Vec<Vec<_>> = values
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .zip(&kept)
                    .filter_map(|(v, keep)| keep.then_some(v))
                    .collect()
            })
            .collect();
        let columns = range
            .col_range()
            .filter(|c| !d.is_virtual_col(*c))
            .filter_map(|c| d.column_meta(c))
            .map(|m| saveslot_core::ColumnMeta {
                name: m.name.clone(),
                type_oid: m.type_oid,
                type_name: Some(m.type_name.clone()),
                origin: None,
            })
            .collect();
        let rows = values
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|v| v.map_or(saveslot_core::Cell::Null, saveslot_core::Cell::text))
                    .collect()
            })
            .collect();
        Ok(((columns, rows), selected.is_some()))
    }

    /// The rows the template editor previews when opened from this tab.
    pub fn template_sample(&self, cx: &App) -> Option<crate::template_tab::Sample> {
        let ((columns, mut rows), _) = self.template_input(cx).ok()?;
        rows.truncate(crate::template_tab::SAMPLE_ROWS);
        let engine = self.table()?.read(cx).delegate().engine();
        Some(crate::template_tab::Sample {
            label: format!("{}.{}", self.object.schema, self.object.name),
            kind: "table",
            columns,
            rows,
            engine,
        })
    }

    /// Copy the selection rendered by user extractor `name`.
    pub fn copy_with_template(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let res = crate::extractors::Extractors::find(cx, name)
            .ok_or_else(|| format!("The template {name} is gone or has an error."))
            .and_then(|tpl| {
                let ((columns, rows), selected) = self.template_input(cx)?;
                if !selected {
                    return Err(t!("copy-select-first"));
                }
                let engine = self
                    .table()
                    .ok_or(t!("copy-loading"))?
                    .read(cx)
                    .delegate()
                    .engine();
                let source = saveslot_transfer::template::TemplateSource {
                    kind: "selection",
                    name: format!("{}.{}", self.object.schema, self.object.name),
                    dialect: engine,
                };
                crate::extractors::render(
                    &tpl,
                    source,
                    &columns,
                    &rows,
                    crate::export::CLIPBOARD_LIMIT,
                )
            });
        match res {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(m) => notify(window, cx, Notice::new(Severity::Info, t!("copy-title"), m)),
        }
    }

    pub fn copy(&mut self, format: CopyAs, window: &mut Window, cx: &mut Context<Self>) {
        match self.copy_text(format, cx) {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(m) => notify(window, cx, Notice::new(Severity::Info, t!("copy-title"), m)),
        }
    }

    // ---- find ------------------------------------------------------------------------------------

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table().is_none() {
            return;
        }
        let input = match &self.find {
            Some(bar) => bar.input.clone(),
            None => {
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(t!("find-placeholder")));
                let sub = cx.subscribe_in(&input, window, |this, input, ev, window, cx| match ev {
                    InputEvent::Change => {
                        let term = input.read(cx).value().to_string();
                        this.set_find_term(&term, window, cx);
                    }
                    InputEvent::PressEnter { .. } => this.find_step(true, window, cx),
                    _ => {}
                });
                self.find = Some(FindBar {
                    input: input.clone(),
                    _sub: sub,
                });
                input
            }
        };
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        if let Some(t) = self.table().cloned() {
            t.update(cx, |t, cx| {
                t.delegate_mut().set_find("");
                cx.notify();
            });
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Search the loaded rows for `term` and go to the first match from the selection.
    pub fn set_find_term(&mut self, term: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.table().cloned() else {
            return;
        };
        t.update(cx, |t, cx| {
            t.delegate_mut().set_find(term);
            cx.notify();
        });
        self.go_to_match(true, true, window, cx);
    }

    pub fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_match(forward, false, window, cx);
    }

    /// Select the next (or previous) match; `inclusive` keeps the selected cell when it matches.
    fn go_to_match(
        &mut self,
        forward: bool,
        inclusive: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.table().cloned() else {
            return;
        };
        t.update(cx, |t, cx| {
            let d = t.delegate();
            let Some(find) = &d.find else {
                return;
            };
            let from = d.focus.or(d.anchor);
            let target = if inclusive && from.is_some_and(|f| find.matches.contains(&f)) {
                from
            } else {
                saveslot_core::find::step(&find.matches, from, forward)
                    .and_then(|i| find.matches.get(i).copied())
            };
            if let Some((r, c)) = target {
                t.delegate_mut().select_cell(r, c, false);
                t.scroll_to_row(r, cx);
                t.scroll_to_col(c, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    /// "Search server-side": the term as a filter over the shown columns, ANDed with the current
    /// filter, applied like a typed one (and so guarded when changes are pending).
    pub fn search_server_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(bar), Some(t)) = (&self.find, self.table()) else {
            return;
        };
        let term = bar.input.read(cx).value().to_string();
        let d = t.read(cx).delegate();
        let columns = d.export_columns();
        let refs: Vec<&str> = columns.iter().map(String::as_str).collect();
        let Ok(search) = search_filter(dialect_for(d.engine()), &refs, &term) else {
            return;
        };
        let current = self.applied_filter.trim().to_owned();
        let text = if current.is_empty() {
            search
        } else {
            format!("({current}) AND ({search})")
        };
        self.filter
            .update(cx, |s, cx| s.set_value(text.clone(), window, cx));
        self.apply_filter(window, cx);
    }

    #[cfg(test)]
    pub fn find_input_for_test(&self) -> Option<Entity<InputState>> {
        self.find.as_ref().map(|b| b.input.clone())
    }

    /// Whether the find bar's input has the focus (typing there must not start a cell edit).
    pub(super) fn find_focused(&self, window: &Window, cx: &App) -> bool {
        self.find
            .as_ref()
            .is_some_and(|b| b.input.read(cx).focus_handle(cx).is_focused(window))
    }

    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bar = self.find.as_ref()?;
        let d = self.table()?.read(cx).delegate();
        let (count, current) = d.find.as_ref().map_or((0, None), |f| {
            let at = d.focus.or(d.anchor);
            (
                f.matches.len(),
                at.and_then(|a| f.matches.iter().position(|m| *m == a)),
            )
        });
        let term = !bar.input.read(cx).value().is_empty();
        let status = match (term, count, current) {
            (false, _, _) => String::new(),
            (true, 0, _) => t!("find-no-matches"),
            (true, n, Some(i)) => t!("find-position", current = i + 1, count = n),
            (true, n, None) => t!("find-count", count = n),
        };
        Some(
            h_flex()
                .key_context(CTX_FIND_BAR)
                .on_action(cx.listener(|this, _: &FindNext, w, cx| this.find_step(true, w, cx)))
                .on_action(
                    cx.listener(|this, _: &FindPrevious, w, cx| this.find_step(false, w, cx)),
                )
                .on_action(cx.listener(|this, _: &CloseFind, w, cx| this.close_find(w, cx)))
                .gap(ui::space::XS)
                .px(ui::space::SM)
                .pb(ui::space::SM)
                .child(div().w(px(260.)).child(Input::new(&bar.input).small()))
                .child(
                    div()
                        .text_size(ui::text::SM)
                        .text_color(cx.theme().muted_foreground)
                        .child(status),
                )
                .child(
                    ui::icon_button(
                        "find-prev",
                        gpui_kit::assets::IconName::ChevronUp,
                        with_keys(t!("find-previous"), "FindPrevious", Area::DataGrid, cx),
                    )
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, w, cx| this.find_step(false, w, cx))),
                )
                .child(
                    ui::icon_button(
                        "find-next",
                        gpui_kit::assets::IconName::ChevronDown,
                        with_keys(t!("find-next"), "FindNext", Area::DataGrid, cx),
                    )
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, w, cx| this.find_step(true, w, cx))),
                )
                .child(
                    Button::new("find-server")
                        .xsmall()
                        .outline()
                        .label(t!("find-server-side"))
                        .tooltip(t!("find-server-side-tooltip"))
                        .disabled(!term)
                        .on_click(cx.listener(|this, _, w, cx| this.search_server_side(w, cx))),
                )
                .child(ui::spacer())
                .child(
                    ui::icon_button(
                        "find-close",
                        gpui_kit::assets::IconName::Close,
                        with_keys(t!("find-close"), "CloseFind", Area::FindBar, cx),
                    )
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, w, cx| this.close_find(w, cx))),
                ),
        )
    }
}

/// Show or hide columns and choose how many stay frozen on the left. Changes apply at once.
struct ColumnsDialog {
    tab: Entity<DataTab>,
}

impl Render for ColumnsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(table) = self.tab.read(cx).table().cloned() else {
            return v_flex();
        };
        let (columns, frozen) = {
            let d = table.read(cx).delegate();
            (d.layout_columns(), d.layout.frozen)
        };
        let visible = columns.iter().filter(|(_, h)| !h).count();
        let mut list = v_flex()
            .id("columns-list")
            .gap(ui::space::XS)
            .max_h(px(360.))
            .overflow_y_scroll();
        for (i, (name, hidden)) in columns.iter().enumerate() {
            let (tab, name2) = (self.tab.clone(), name.clone());
            list = list.child(
                Checkbox::new(("column-shown", i))
                    .label(name.clone())
                    .checked(!hidden)
                    // The last shown column stays.
                    .disabled(!hidden && visible <= 1)
                    .on_click(move |checked: &bool, w, cx| {
                        let (name, show) = (name2.clone(), *checked);
                        tab.update(cx, |t, cx| {
                            t.update_layout(w, cx, |l| l.set_hidden(&name, !show))
                        });
                    }),
            );
        }
        let tab = self.tab.clone();
        let step = move |delta: isize| {
            let tab = tab.clone();
            move |_: &gpui_kit::ClickEvent, w: &mut Window, cx: &mut App| {
                tab.update(cx, |t, cx| {
                    t.update_layout(w, cx, |l| {
                        l.frozen = l.frozen.saturating_add_signed(delta);
                    })
                });
            }
        };
        let tab = self.tab.clone();
        v_flex()
            .gap(ui::space::MD)
            .child(list)
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(div().flex_1().child(t!("columns-frozen", count = frozen)))
                    .child(
                        Button::new("frozen-less")
                            .xsmall()
                            .outline()
                            .label("−")
                            .disabled(frozen == 0)
                            .on_click(step(-1)),
                    )
                    .child(
                        Button::new("frozen-more")
                            .xsmall()
                            .outline()
                            .label("+")
                            .disabled(frozen + 1 >= visible)
                            .on_click(step(1)),
                    ),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("columns-reset")
                        .small()
                        .ghost()
                        .label(t!("columns-reset"))
                        .on_click(move |_, w, cx| {
                            tab.update(cx, |t, cx| {
                                t.update_layout(w, cx, |l| *l = ColumnLayout::default())
                            });
                        }),
                ),
            )
    }
}

type Choice = Entity<SelectState<Vec<SharedString>>>;

/// The display format of one column: only the settings its type uses.
pub struct FormatDialog {
    tab: Entity<DataTab>,
    column: String,
    class: TypeClass,
    grouping: bool,
    decimals: Entity<InputState>,
    pattern: Entity<InputState>,
    zone: Choice,
    binary: Choice,
    boolean: Choice,
    error: Option<String>,
}

const ZONES: [ZoneDisplay; 3] = [ZoneDisplay::Session, ZoneDisplay::Local, ZoneDisplay::Utc];
const BINARIES: [BinaryDisplay; 3] = [
    BinaryDisplay::Hex,
    BinaryDisplay::Base64,
    BinaryDisplay::Text,
];
const BOOLS: [BoolDisplay; 2] = [BoolDisplay::Text, BoolDisplay::CheckBox];

impl FormatDialog {
    fn new(
        tab: Entity<DataTab>,
        column: String,
        class: TypeClass,
        f: ColumnFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let decimals = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(t!("format-decimals-as-is"));
            if let Some(d) = f.decimals {
                s.set_value(d.to_string(), window, cx);
            }
            s
        });
        let pattern = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("%Y-%m-%d %H:%M:%S");
            if let Some(p) = &f.pattern {
                s.set_value(p.clone(), window, cx);
            }
            s
        });
        let mut choice = |labels: Vec<String>, at: usize| {
            let labels: Vec<SharedString> = labels.into_iter().map(Into::into).collect();
            cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(at)), window, cx))
        };
        let zone = choice(
            vec![
                t!("format-zone-session"),
                t!("format-zone-local"),
                t!("format-zone-utc"),
            ],
            ZONES.iter().position(|z| *z == f.zone).unwrap_or(0),
        );
        let binary = choice(
            vec![
                t!("format-binary-hex"),
                t!("format-binary-base64"),
                t!("format-binary-text"),
            ],
            BINARIES.iter().position(|b| *b == f.binary).unwrap_or(0),
        );
        let boolean = choice(
            vec![t!("format-bool-text"), t!("format-bool-check-box")],
            BOOLS.iter().position(|b| *b == f.boolean).unwrap_or(0),
        );
        Self {
            tab,
            column,
            class,
            grouping: f.grouping,
            decimals,
            pattern,
            zone,
            binary,
            boolean,
            error: None,
        }
    }

    /// The format the dialog describes, or what is wrong with it.
    fn format(&self, cx: &App) -> Result<ColumnFormat, String> {
        let pick = |c: &Choice| c.read(cx).selected_index(cx).map_or(0, |i| i.row);
        let decimals = self.decimals.read(cx).value().trim().to_owned();
        let decimals = if decimals.is_empty() {
            None
        } else {
            match decimals.parse::<u8>() {
                Ok(d) if d <= 20 => Some(d),
                _ => return Err(t!("format-bad-decimals")),
            }
        };
        let pattern = self.pattern.read(cx).value().trim().to_owned();
        let pattern = if pattern.is_empty() {
            None
        } else if valid_pattern(&pattern) {
            Some(pattern)
        } else {
            return Err(t!("format-bad-pattern"));
        };
        let mut f = ColumnFormat::default();
        match self.class {
            TypeClass::Number => {
                f.grouping = self.grouping;
                f.decimals = decimals;
            }
            TypeClass::Timestamp => {
                f.pattern = pattern;
                f.zone = ZONES.get(pick(&self.zone)).copied().unwrap_or_default();
            }
            TypeClass::Bytea => {
                f.binary = BINARIES
                    .get(pick(&self.binary))
                    .copied()
                    .unwrap_or_default();
            }
            TypeClass::Bool => {
                f.boolean = BOOLS.get(pick(&self.boolean)).copied().unwrap_or_default();
            }
            _ => {}
        }
        Ok(f)
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.format(cx) {
            Ok(f) => {
                let column = self.column.clone();
                self.tab
                    .update(cx, |t, cx| t.set_column_format(&column, f, window, cx));
                window.close_dialog(cx);
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }

    #[cfg(test)]
    pub fn set_for_test(
        &mut self,
        grouping: bool,
        decimals: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grouping = grouping;
        self.decimals
            .update(cx, |s, cx| s.set_value(decimals.to_owned(), window, cx));
    }

    #[cfg(test)]
    pub fn apply_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply(window, cx);
    }

    #[cfg(test)]
    pub fn error_for_test(&self) -> Option<String> {
        self.error.clone()
    }
}

impl Render for FormatDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: String, control: gpui_kit::AnyElement| {
            h_flex()
                .gap(ui::space::SM)
                .child(div().w(px(130.)).child(label))
                .child(div().flex_1().child(control))
        };
        use gpui_kit::IntoElement as _;
        let mut body = v_flex().gap(ui::space::SM);
        match self.class {
            TypeClass::Number => {
                body = body
                    .child(
                        Checkbox::new("format-grouping")
                            .label(t!("format-grouping"))
                            .checked(self.grouping)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.grouping = *checked;
                                cx.notify();
                            })),
                    )
                    .child(row(
                        t!("format-decimals"),
                        Input::new(&self.decimals).small().into_any_element(),
                    ));
            }
            TypeClass::Timestamp => {
                body = body
                    .child(row(
                        t!("format-pattern"),
                        Input::new(&self.pattern).small().into_any_element(),
                    ))
                    .child(
                        div()
                            .text_size(ui::text::SM)
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("format-pattern-help")),
                    )
                    .child(row(
                        t!("format-zone"),
                        Select::new(&self.zone).small().into_any_element(),
                    ));
            }
            TypeClass::Bytea => {
                body = body.child(row(
                    t!("format-binary"),
                    Select::new(&self.binary).small().into_any_element(),
                ));
            }
            TypeClass::Bool => {
                body = body.child(row(
                    t!("format-bool"),
                    Select::new(&self.boolean).small().into_any_element(),
                ));
            }
            _ => {}
        }
        if let Some(e) = &self.error {
            body = body.child(
                div()
                    .text_size(ui::text::SM)
                    .text_color(cx.theme().danger)
                    .child(e.clone()),
            );
        }
        let column = self.column.clone();
        let tab = self.tab.clone();
        body.child(
            h_flex()
                .gap(ui::space::XS)
                .justify_end()
                .child(
                    Button::new("format-reset")
                        .small()
                        .ghost()
                        .label(t!("format-reset"))
                        .on_click(move |_, w, cx| {
                            tab.update(cx, |t, cx| {
                                t.set_column_format(&column, ColumnFormat::default(), w, cx)
                            });
                            w.close_dialog(cx);
                        }),
                )
                .child(
                    Button::new("format-cancel")
                        .small()
                        .ghost()
                        .label(t!("format-cancel"))
                        .on_click(|_, w, cx| w.close_dialog(cx)),
                )
                .child(
                    Button::new("format-apply")
                        .small()
                        .primary()
                        .label(t!("format-apply"))
                        .on_click(cx.listener(|this, _, w, cx| this.apply(w, cx))),
                ),
        )
    }
}
