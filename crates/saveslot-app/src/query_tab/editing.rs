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
        if self.is_running() {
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
    pub(super) fn render_problems(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let muted = cx.theme().muted_foreground;
        let (danger, warn) = (cx.theme().danger, cx.theme().warning);
        if self.language.problems.is_empty() {
            return div()
                .p_2()
                .child(Label::new("No problems found in this script.").text_color(muted))
                .into_any_element();
        }
        v_flex()
            .id("problems")
            .overflow_y_scroll()
            .size_full()
            .p_2()
            .gap_1()
            .children(self.language.problems.iter().enumerate().map(|(i, p)| {
                let range = p.range.clone();
                h_flex()
                    .id(("problem", i))
                    .gap_2()
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.reveal_range(range.clone(), w, cx)),
                    )
                    .child(
                        Label::new(match p.severity {
                            Severity::Error => "Error",
                            Severity::Warning => "Warning",
                        })
                        .text_color(match p.severity {
                            Severity::Error => danger,
                            Severity::Warning => warn,
                        }),
                    )
                    .child(Label::new(format!("{}:{}", p.line, p.column)).text_color(muted))
                    .child(Label::new(p.message.clone()))
            }))
            .into_any_element()
    }

    pub(super) fn render_structure(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let muted = cx.theme().muted_foreground;
        if self.language.structure.is_empty() {
            return div()
                .p_2()
                .child(Label::new("The script has no statements yet.").text_color(muted))
                .into_any_element();
        }
        let current = self.language.caret_row;
        v_flex()
            .id("structure")
            .overflow_y_scroll()
            .size_full()
            .p_2()
            .gap_1()
            .children(self.language.structure.iter().enumerate().map(|(i, r)| {
                let at = r.range.start..r.range.start;
                let tag = match r.kind {
                    saveslot_lang::OutlineKind::Statement => "",
                    saveslot_lang::OutlineKind::Cte => "with ",
                    saveslot_lang::OutlineKind::Subquery => "",
                };
                let mut row = h_flex()
                    .id(("structure-row", i))
                    .pl(px(14. * r.depth as f32))
                    .px_1()
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.reveal_range(at.clone(), w, cx)),
                    )
                    .child(Label::new(format!("{tag}{}", r.label)));
                if current == Some(i) {
                    row = row.bg(cx.theme().accent);
                }
                row.into_any_element()
            }))
            .into_any_element()
    }

    /// The line under the editor, when there is something to say.
    pub(super) fn render_hint(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let muted = cx.theme().muted_foreground;
        let hint = self.language.hint.as_ref()?;
        let line = h_flex().px_2().gap_1().text_color(muted);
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
                .child(Label::new(format!("Value for column {name}")))
                .into_any_element(),
        })
    }
}
