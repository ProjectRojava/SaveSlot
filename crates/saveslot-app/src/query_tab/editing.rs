//! Structural editing commands of the SQL editor, the Problems and Structure panels and the
//! hint line (Phase 11k). The logic is in `saveslot_lang::editing`; this module applies its edits
//! to the editor and keeps the caret-dependent state.

use gpui_kit::component::input::ShowHover;
use lsp_types as lsp;
use saveslot_lang::{CaseMode, OutlineItem, Severity, SqlDialect, TextEdit};

use super::*;

/// A diagnostic as the Problems panel lists it.
#[derive(Debug, Clone)]
pub struct Problem {
    pub range: Range<usize>,
    /// 1-based.
    pub line: usize,
    pub column: usize,
    pub severity: Severity,
    /// The id of the diagnostic or inspection (`syntax`, `null-comparison`, …).
    pub code: &'static str,
    pub message: String,
}

/// One row of the Structure panel.
#[derive(Debug, Clone)]
pub struct StructureRow {
    pub depth: usize,
    pub label: String,
    pub range: Range<usize>,
    pub kind: saveslot_lang::OutlineKind,
}

/// What the lower editor panel shows while no result is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    Output,
    Problems,
    Structure,
    Plan,
}

/// The line under the editor: parameter info inside a call, the column of the value under the
/// caret inside `INSERT … VALUES`.
#[derive(Debug, Clone, PartialEq)]
pub enum Hint {
    /// `label`, and the byte range of the active parameter inside it.
    Signature {
        label: String,
        active: Option<Range<usize>>,
    },
    Column(String),
}

pub(super) fn flatten(items: &[OutlineItem], depth: usize, out: &mut Vec<StructureRow>) {
    for i in items {
        out.push(StructureRow {
            depth,
            label: i.label.clone(),
            range: i.range.clone(),
            kind: i.kind,
        });
        flatten(&i.children, depth + 1, out);
    }
}

impl QueryTab {
    fn dialect(&self) -> SqlDialect {
        self.language.dialect()
    }

    /// Replace `edit.range` and select `select` (offsets of the new text) as one undo step.
    fn apply_edit(
        &mut self,
        edit: TextEdit,
        select: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |e, cx| {
            let rope = e.text().clone();
            let range = lsp::Range::new(
                rope.offset_to_position(edit.range.start),
                rope.offset_to_position(edit.range.end),
            );
            e.apply_lsp_edits(
                &vec![lsp::TextEdit {
                    range,
                    new_text: edit.text,
                }],
                window,
                cx,
            );
            e.set_selected_range(select, cx);
        });
    }

    fn selection_and_text(&self, cx: &gpui_kit::App) -> (String, Range<usize>) {
        let e = self.editor.read(cx);
        (e.value().to_string(), e.selected_range())
    }

    /// What is selected, if anything is.
    pub fn selected_text(&self, cx: &gpui_kit::App) -> Option<String> {
        let (text, range) = self.selection_and_text(cx);
        let selected = text.get(range).filter(|s| !s.is_empty());
        selected.map(str::to_string)
    }

    pub fn extend_selection(&mut self, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        let Some(next) = saveslot_lang::extend_selection(&text, self.dialect(), sel.clone()) else {
            return;
        };
        self.language.selection_stack.push(sel);
        self.editor
            .update(cx, |e, cx| e.set_selected_range(next, cx));
    }

    pub fn shrink_selection(&mut self, cx: &mut Context<Self>) {
        let (_, sel) = self.selection_and_text(cx);
        // The stack only holds what Extend walked through; anything else is a new selection.
        while let Some(prev) = self.language.selection_stack.pop() {
            if sel.start <= prev.start && prev.end <= sel.end && prev != sel {
                self.editor
                    .update(cx, |e, cx| e.set_selected_range(prev, cx));
                return;
            }
        }
    }

    pub fn toggle_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        let edit = saveslot_lang::toggle_line_comment(&text, sel.clone());
        let delta = edit.text.len() as isize - edit.range.len() as isize;
        let select = if sel.is_empty() {
            let at = (sel.start as isize + delta).max(edit.range.start as isize) as usize;
            at..at
        } else {
            edit.range.start..edit.range.start + edit.text.len()
        };
        self.apply_edit(edit, select, window, cx);
    }

    pub fn toggle_block_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        let edit = saveslot_lang::toggle_block_comment(&text, self.dialect(), sel);
        let select = edit.range.start..edit.range.start + edit.text.len();
        self.apply_edit(edit, select, window, cx);
    }

    pub fn duplicate_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        let (edit, caret) = saveslot_lang::duplicate_lines(&text, sel);
        self.apply_edit(edit, caret..caret, window, cx);
    }

    pub fn move_statement(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        if let Some((edit, moved)) =
            saveslot_lang::move_statement(&text, self.dialect(), sel.start, up)
        {
            self.apply_edit(edit, moved, window, cx);
        }
    }

    pub fn join_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        if let Some(edit) = saveslot_lang::join_lines(&text, sel) {
            let at = edit.range.start + edit.text.len();
            self.apply_edit(edit, at..at, window, cx);
        }
    }

    /// Change the case of the selection, or of the word at the caret when nothing is selected.
    pub fn convert_case(&mut self, mode: CaseMode, window: &mut Window, cx: &mut Context<Self>) {
        let (text, sel) = self.selection_and_text(cx);
        let range = if sel.is_empty() {
            match saveslot_lang::extend_selection(&text, self.dialect(), sel.clone()) {
                Some(r) if !text[r.clone()].contains(char::is_whitespace) => r,
                _ => return,
            }
        } else {
            sel.clone()
        };
        if let Some(edit) = saveslot_lang::convert_case(&text, range, mode) {
            let keep = if sel.is_empty() {
                sel
            } else {
                edit.range.clone()
            };
            self.apply_edit(edit, keep, window, cx);
        }
    }

    /// Jump to where the name at the caret is declared: an alias or CTE in the script, or a
    /// table or view in the explorer.
    pub fn go_to_declaration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.editor.read(cx).cursor();
        self.open_declaration(offset, window, cx);
    }

    /// Run only the subquery or `WITH` body under the caret (the nested-statement choice that
    /// Ctrl+Enter does not offer).
    pub fn run_inner_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_running() || self.refuse_without_server(window, cx) {
            return;
        }
        let (text, sel) = self.selection_and_text(cx);
        match saveslot_lang::inner_query_at(&text, self.dialect(), sel.start) {
            Some(range) => {
                let sql = text[range.clone()].to_owned();
                self.run_statements(vec![(sql, range.start)], window, cx);
            }
            None => notify(
                window,
                cx,
                UiNotice::new(
                    crate::notify::Severity::Info,
                    "No subquery here",
                    "Put the cursor inside a subquery or a WITH query.",
                ),
            ),
        }
    }

    pub fn fold_all(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.fold_all(cx));
    }

    pub fn unfold_all(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.unfold_all(cx));
    }

    /// Show the hover card of the name at the caret (Ctrl+Q).
    pub fn quick_documentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        window.dispatch_action(Box::new(ShowHover), cx);
    }

    // ---- Problems and Structure ------------------------------------------------------------

    pub fn problems(&self) -> &[Problem] {
        &self.language.problems
    }

    #[cfg(test)]
    pub fn structure_for_test(&self) -> &[StructureRow] {
        &self.language.structure
    }

    pub fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = panel;
        self.active = None;
        cx.notify();
    }

    /// Select `range` in the editor and give it the focus.
    pub fn reveal_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(range, cx);
        });
        let focus = self.editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// The Structure row holding the caret, to highlight it.
    #[cfg(test)]
    pub fn structure_row_at_caret_for_test(&self) -> Option<usize> {
        self.language.caret_row
    }

    #[cfg(test)]
    pub fn hint_for_test(&self) -> Option<&Hint> {
        self.language.hint.as_ref()
    }

    pub fn toggle_hints(&mut self, cx: &mut Context<Self>) {
        self.language.hints_on = !self.language.hints_on;
        self.update_caret_state(cx);
        cx.notify();
    }

    pub fn hints_on(&self) -> bool {
        self.language.hints_on
    }

    /// Recompute what depends on the caret: the Structure row and the hint line.
    pub(super) fn update_caret_state(&mut self, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let e = self.editor.read(cx);
            (e.value().to_string(), e.cursor())
        };
        let row = self
            .language
            .structure
            .iter()
            .enumerate()
            .filter(|(_, r)| r.range.start <= cursor && cursor <= r.range.end)
            .max_by_key(|(_, r)| r.depth)
            .map(|(i, _)| i);
        let hint = self
            .language
            .hints_on
            .then(|| self.language.hint_at(&text, cursor))
            .flatten();
        if row != self.language.caret_row || hint != self.language.hint {
            self.language.caret_row = row;
            self.language.hint = hint;
            cx.notify();
        }
    }
}

impl QueryTab {
    /// `Tab`: expand the template spelled before the caret and select its first placeholder, or
    /// move on to the next placeholder of the last expansion. `false` leaves the key to the
    /// editor (indent).
    pub fn expand_template(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (text, caret) = {
            let e = self.editor.read(cx);
            (e.value().to_string(), e.cursor())
        };
        let lang = &mut self.language;
        if lang.tab_stop_span.contains(&caret) || lang.tab_stop_span.end == caret {
            let next = lang.tab_stops.get(lang.tab_stop_next).cloned();
            if let Some(stop) = next {
                lang.tab_stop_next += 1;
                self.editor
                    .update(cx, |e, cx| e.set_selected_range(stop, cx));
                return true;
            }
        }
        lang.tab_stops.clear();
        let Some((word, expansion)) = lang.template_at(&text, caret) else {
            return false;
        };
        let start = word.start;
        let stops: Vec<Range<usize>> = expansion
            .placeholders
            .iter()
            .map(|p| p.start + start..p.end + start)
            .collect();
        let end = start + expansion.text.len();
        let first = stops.first().cloned();
        let landing = expansion.end.map_or(end, |e| start + e);
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(word, cx);
            e.replace(expansion.text.clone(), window, cx);
            match &first {
                Some(f) => e.set_selected_range(f.clone(), cx),
                None => e.set_selected_range(landing..landing, cx),
            }
        });
        let lang = &mut self.language;
        lang.tab_stop_next = usize::from(first.is_some());
        lang.tab_stops = stops;
        lang.tab_stop_span = start..end;
        true
    }

    pub(super) fn render_problems(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (muted, hover) = (cx.theme().muted_foreground, cx.theme().list_hover);
        let (danger, warn) = (cx.theme().danger, cx.theme().warning);
        if self.language.problems.is_empty() {
            return panel_note(IconName::CircleCheck, t!("query-no-problems"), cx);
        }
        // Grouped by diagnostic or inspection id, the group with the worst problem first.
        let rank = |s: Severity| match s {
            Severity::Error => 0,
            Severity::Warning => 1,
            Severity::WeakWarning => 2,
        };
        let mut groups: Vec<(&'static str, Vec<usize>)> = Vec::new();
        for (i, p) in self.language.problems.iter().enumerate() {
            match groups.iter_mut().find(|(code, _)| *code == p.code) {
                Some((_, rows)) => rows.push(i),
                None => groups.push((p.code, vec![i])),
            }
        }
        let worst = |rows: &[usize]| {
            rows.iter()
                .map(|&i| rank(self.language.problems[i].severity))
                .min()
        };
        groups.sort_by_key(|(_, rows)| worst(rows));
        let mut list = v_flex()
            .id("problems")
            .overflow_y_scroll()
            .size_full()
            .py(ui::space::XS);
        for (code, rows) in groups {
            list = list.child(
                div()
                    .px(ui::space::MD)
                    .pt(ui::space::SM)
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .child(t!("query-problem-group", code = code, count = rows.len())),
            );
            for i in rows {
                let p = &self.language.problems[i];
                let range = p.range.clone();
                let (icon, color, what) = match p.severity {
                    Severity::Error => (IconName::CircleX, danger, t!("query-problem-error")),
                    Severity::Warning => {
                        (IconName::TriangleAlert, warn, t!("query-problem-warning"))
                    }
                    Severity::WeakWarning => {
                        (IconName::Info, muted, t!("query-problem-weak-warning"))
                    }
                };
                list = list.child(
                    h_flex()
                        .id(("problem", i))
                        .h(px(26.))
                        .px(ui::space::MD)
                        .gap(ui::space::SM)
                        .text_size(ui::text::MD)
                        .cursor_pointer()
                        .hover(|s| s.bg(hover))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.reveal_range(range.clone(), w, cx)
                        }))
                        .child(Icon::new(icon).size_3p5().text_color(color).flex_shrink_0())
                        .child(div().min_w_0().truncate().child(p.message.clone()))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(ui::text::SM)
                                .text_color(muted)
                                .child(t!(
                                    "query-problem-at",
                                    kind = what,
                                    line = p.line,
                                    column = p.column
                                )),
                        ),
                );
            }
        }
        list.into_any_element()
    }

    pub(super) fn render_structure(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (muted, hover, active) = (
            cx.theme().muted_foreground,
            cx.theme().list_hover,
            cx.theme().list_active,
        );
        if self.language.structure.is_empty() {
            return panel_note(IconName::ListTree, t!("query-no-statements"), cx);
        }
        let current = self.language.caret_row;
        v_flex()
            .id("structure")
            .overflow_y_scroll()
            .size_full()
            .py(ui::space::XS)
            .children(self.language.structure.iter().enumerate().map(|(i, r)| {
                let at = r.range.start..r.range.start;
                let (icon, tag) = match r.kind {
                    saveslot_lang::OutlineKind::Statement => (IconName::SquareTerminal, ""),
                    saveslot_lang::OutlineKind::Cte => (IconName::Braces, "with "),
                    saveslot_lang::OutlineKind::Subquery => (IconName::Parentheses, ""),
                };
                h_flex()
                    .id(("structure-row", i))
                    .h(px(26.))
                    .pl(px(12. + 16. * r.depth as f32))
                    .pr(ui::space::MD)
                    .gap(ui::space::SM)
                    .text_size(ui::text::MD)
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .when(current == Some(i), |row| row.bg(active))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.reveal_range(at.clone(), w, cx)),
                    )
                    .child(Icon::new(icon).size_3p5().text_color(muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("{tag}{}", r.label)),
                    )
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// The line under the editor, when there is something to say.
    pub(super) fn render_hint(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let muted = cx.theme().muted_foreground;
        let hint = self.language.hint.as_ref()?;
        let line = h_flex()
            .flex_shrink_0()
            .h(ui::FOOTER_HEIGHT)
            .px(ui::space::MD)
            .gap(ui::space::XS)
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().tab_bar)
            .text_size(ui::text::SM)
            .text_color(muted)
            .child(Icon::new(IconName::Info).size_3().mr(ui::space::XS));
        Some(match hint {
            Hint::Signature { label, active } => {
                let (before, mid, after) = match active {
                    Some(r)
                        if r.end <= label.len()
                            && label.is_char_boundary(r.start)
                            && label.is_char_boundary(r.end) =>
                    {
                        (&label[..r.start], &label[r.clone()], &label[r.end..])
                    }
                    _ => (label.as_str(), "", ""),
                };
                line.child(Label::new(before.to_owned()))
                    .child(Label::new(mid.to_owned()).text_color(cx.theme().foreground))
                    .child(Label::new(after.to_owned()))
                    .into_any_element()
            }
            Hint::Column(name) => line
                .child(Label::new(t!("query-hint-column", name = name.clone())))
                .into_any_element(),
        })
    }
}

/// A quiet one-line state for a results panel (nothing to list).
pub(super) fn panel_note(icon: IconName, text: String, cx: &gpui_kit::App) -> gpui_kit::AnyElement {
    h_flex()
        .p(ui::space::MD)
        .gap(ui::space::SM)
        .text_size(ui::text::MD)
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon).size_3p5())
        .child(text)
        .into_any_element()
}
