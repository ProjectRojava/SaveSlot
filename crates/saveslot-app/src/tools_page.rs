//! Settings → External tools (ADR-104): the tools on the left, one of them on the right. It edits a
//! copy, and Save writes what differs from the file.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    IndentInline, Input, InputEvent, InputState, OutdentInline, Textarea, TextareaState,
};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use saveslot_core::external_tool::{ExternalTool, Placeholder, ToolOutput, ToolProblem, same_name};
use saveslot_store::StoreError;

use crate::i18n::t;
use crate::state::AppState;
use crate::ui;

const LIST_WIDTH: f32 = 190.;
const LABEL_WIDTH: f32 = 110.;
const ARGUMENTS_HEIGHT: f32 = 110.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Name,
    Program,
    Arguments,
    Folder,
}

/// A tool as it is being edited.
struct Row {
    /// Its name in the file; `None` for one that is not there yet.
    was: Option<String>,
    tool: ExternalTool,
}

impl Row {
    /// Just added, with nothing in it: as good as not there.
    fn is_blank(&self) -> bool {
        self.was.is_none() && self.tool == ExternalTool::default()
    }
}

pub struct ToolsPage {
    /// The tools of the file when the page read it.
    base: Vec<ExternalTool>,
    /// What is wrong with the file.
    notes: Vec<String>,
    rows: Vec<Row>,
    shown: usize,
    name: Entity<InputState>,
    program: Entity<InputState>,
    arguments: Entity<TextareaState>,
    folder: Entity<InputState>,
    /// A save was tried: what is still missing is a problem from now on.
    tried: bool,
    _subs: Vec<Subscription>,
    _browse: Option<Task<()>>,
}

fn lines_of(arguments: &[String]) -> String {
    arguments.join("\n")
}

impl ToolsPage {
    /// Reads the file.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let loaded = cx.global::<AppState>().store.load_tools();
        let [name, program, folder] = [(); 3].map(|()| cx.new(|cx| InputState::new(window, cx)));
        let arguments = cx.new(|cx| TextareaState::new(window, cx));
        let mut subs = Vec::new();
        for input in [&name, &program, &folder] {
            subs.push(
                cx.subscribe(input, |this: &mut Self, _, ev: &InputEvent, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.typed(cx);
                    }
                }),
            );
        }
        subs.push(
            cx.subscribe(&arguments, |this: &mut Self, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.typed(cx);
                }
            }),
        );
        let rows = loaded.tools.iter().map(|t| Row {
            was: Some(t.name.clone()),
            tool: t.clone(),
        });
        let mut this = Self {
            rows: rows.collect(),
            base: loaded.tools,
            notes: loaded.notes,
            shown: 0,
            name,
            program,
            arguments,
            folder,
            tried: false,
            _subs: subs,
            _browse: None,
        };
        this.show(0, window, cx);
        this
    }

    #[cfg(test)]
    pub fn shown(&self) -> Option<&ExternalTool> {
        Some(&self.rows.get(self.shown)?.tool)
    }

    /// Takes over what the fields say. A field that still shows what the tool has changes nothing:
    /// an argument written by hand may have no line of its own.
    fn typed(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get_mut(self.shown) else {
            return;
        };
        let tool = &mut row.tool;
        for (input, kept) in [
            (&self.name, &mut tool.name),
            (&self.program, &mut tool.program),
            (&self.folder, &mut tool.folder),
        ] {
            let text = input.read(cx).value();
            if text.as_str() != kept.as_str() {
                *kept = text.trim().to_string();
            }
        }
        let text = self.arguments.read(cx).value();
        if text.as_str() != lines_of(&tool.arguments) {
            let lines = text.lines().filter(|l| !l.is_empty());
            tool.arguments = lines.map(str::to_string).collect();
        }
        cx.notify();
    }

    fn show(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = ix.min(self.rows.len().saturating_sub(1));
        let blank = ExternalTool::default();
        let tool = self.rows.get(self.shown).map_or(&blank, |r| &r.tool);
        for (input, text) in [
            (&self.name, &tool.name),
            (&self.program, &tool.program),
            (&self.folder, &tool.folder),
        ] {
            let text = text.clone();
            input.update(cx, |i, cx| i.set_value(text, window, cx));
        }
        let text = lines_of(&tool.arguments);
        self.arguments
            .update(cx, |a, cx| a.set_value(text, window, cx));
        cx.notify();
    }

    fn add(&mut self, tool: ExternalTool, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.push(Row { was: None, tool });
        self.show(self.rows.len() - 1, window, cx);
        self.name.update(cx, |i, cx| i.focus(window, cx));
    }

    /// A copy of the tool shown, under a name of its own.
    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut tool) = self.rows.get(self.shown).map(|r| r.tool.clone()) else {
            return;
        };
        let base = t!("tools-copy", name = tool.name.clone());
        tool.name.clone_from(&base);
        let mut n = 2;
        while self
            .rows
            .iter()
            .any(|r| same_name(&r.tool.name, &tool.name))
        {
            tool.name = format!("{base} {n}");
            n += 1;
        }
        self.add(tool, window, cx);
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown < self.rows.len() {
            self.rows.remove(self.shown);
            self.show(self.shown, window, cx);
        }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self._browse = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };
            this.update_in(cx, |this, window, cx| {
                let path = path.display().to_string();
                this.program
                    .update(cx, |i, cx| i.set_value(path, window, cx));
                this.typed(cx);
            })
            .ok();
        }));
    }

    // ---- saving ------------------------------------------------------------------------------

    fn is_changed(&self, row: &Row) -> bool {
        match &row.was {
            None => !row.is_blank(),
            Some(was) => !self.base.iter().any(|t| t.name == *was && *t == row.tool),
        }
    }

    /// The tools of the file that were deleted here.
    fn removed(&self) -> impl Iterator<Item = &str> {
        let here = |t: &&ExternalTool| self.rows.iter().any(|r| r.was.as_ref() == Some(&t.name));
        let gone = self.base.iter().filter(move |t| !here(t));
        gone.map(|t| t.name.as_str())
    }

    pub fn changed(&self) -> usize {
        self.rows.iter().filter(|r| self.is_changed(r)).count() + self.removed().count()
    }

    fn problem_of(&self, ix: usize) -> Option<ToolProblem> {
        let row = self.rows.get(ix).filter(|r| !r.is_blank())?;
        let others = self.rows.iter().enumerate().filter(|(i, _)| *i != ix);
        let others: Vec<&str> = others.map(|(_, r)| r.tool.name.as_str()).collect();
        row.tool.check(&others).err()
    }

    /// Shows the first tool that cannot be saved as it is, if there is one.
    pub fn show_problem(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let bad = (0..self.rows.len()).find(|ix| self.problem_of(*ix).is_some());
        self.tried = bad.is_some();
        if let Some(ix) = bad {
            self.show(ix, window, cx);
        }
        bad.is_some()
    }

    /// Writes what was changed here, over the file as it is now.
    pub fn save(&mut self, cx: &mut Context<Self>) -> Result<(), StoreError> {
        if self.changed() == 0 {
            return Ok(());
        }
        let store = cx.global::<AppState>().store.clone();
        let changed: Vec<&Row> = self.rows.iter().filter(|r| self.is_changed(r)).collect();
        let there = store.load_tools().tools;
        let taken = changed.iter().find(|row| {
            let mut new = there
                .iter()
                .filter(|t| !self.base.iter().any(|b| same_name(&b.name, &t.name)));
            new.any(|t| same_name(&t.name, &row.tool.name))
        });
        if let Some(row) = taken {
            let name = row.tool.name.clone();
            return Err(StoreError::Invalid(t!(
                "tools-added-meanwhile",
                name = name
            )));
        }
        store.change_tools(|doc| {
            self.removed().for_each(|name| doc.remove(name));
            // First out of the way: two tools may have swapped their names.
            let between = |ix: usize| format!("\u{1}{ix}");
            for (ix, row) in changed.iter().enumerate() {
                let name = between(ix);
                let tool = ExternalTool {
                    name: name.clone(),
                    ..row.tool.clone()
                };
                doc.set(Some(row.was.as_deref().unwrap_or(&name)), &tool);
            }
            for (ix, row) in changed.iter().enumerate() {
                doc.set(Some(&between(ix)), &row.tool);
            }
        })
    }

    // ---- drawing -----------------------------------------------------------------------------

    /// A line under a field, in line with the controls.
    fn below(text: String, color: gpui_kit::Hsla) -> Div {
        div().pl(px(LABEL_WIDTH + 8.)).child(
            ui::named_label(text)
                .text_size(ui::text::SM)
                .text_color(color),
        )
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let mut list = v_flex().id("tools").gap(px(2.)).flex_1().min_h_0();
        for (ix, row) in self.rows.iter().enumerate() {
            let name = match row.tool.name.as_str() {
                "" => t!("tools-new"),
                name => name.to_string(),
            };
            let mut button = Button::new(("tool", ix))
                .debug_selector(move || format!("tool-{ix}"))
                .ghost()
                .small()
                .w_full()
                .selected(ix == self.shown)
                .accessibility_label(name.clone())
                // As wide as its row: a button puts what is narrower in the middle.
                .child(div().flex_1().min_w_0().truncate().child(name))
                .on_click(cx.listener(move |this, _, w, cx| this.show(ix, w, cx)));
            if self.tried && self.problem_of(ix).is_some() {
                button = button.icon(IconName::TriangleAlert);
            }
            list = list.child(button);
        }
        let nothing = self.rows.is_empty();
        v_flex()
            .w(px(LIST_WIDTH))
            .h_full()
            .flex_shrink_0()
            .gap(ui::space::SM)
            .child(list.overflow_y_scroll())
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        ui::icon_button("tools-add", IconName::Plus, t!("tools-new"))
                            .debug_selector(|| "tools-add".into())
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.add(ExternalTool::default(), w, cx)
                            })),
                    )
                    .child(
                        ui::icon_button("tools-duplicate", IconName::Copy, t!("tools-duplicate"))
                            .debug_selector(|| "tools-duplicate".into())
                            .disabled(nothing)
                            .on_click(cx.listener(|this, _, w, cx| this.duplicate(w, cx))),
                    )
                    .child(
                        ui::icon_button("tools-remove", IconName::Trash, t!("tools-delete"))
                            .debug_selector(|| "tools-remove".into())
                            .disabled(nothing)
                            .on_click(cx.listener(|this, _, w, cx| this.remove(w, cx))),
                    ),
            )
    }

    /// The problem of the tool shown, with the field it belongs to. What is only missing is not
    /// held against somebody who is still typing.
    fn problem_shown(&self) -> Option<(Field, String)> {
        let problem = self.problem_of(self.shown)?;
        let tool = &self.rows.get(self.shown)?.tool;
        let field = match &problem {
            ToolProblem::NoName | ToolProblem::NameTaken => Field::Name,
            ToolProblem::NoProgram | ToolProblem::PlaceholderInProgram => Field::Program,
            ToolProblem::FolderNotFull => Field::Folder,
            ToolProblem::Unknown(name) if tool.folder.contains(name.as_str()) => Field::Folder,
            ToolProblem::Unknown(_)
            | ToolProblem::Secret { .. }
            | ToolProblem::ControlCharacter => Field::Arguments,
        };
        let missing = matches!(problem, ToolProblem::NoName | ToolProblem::NoProgram);
        (self.tried || !missing).then(|| (field, t!("tools-problem", why = problem.to_string())))
    }

    fn form(&self, cx: &mut Context<Self>) -> AnyElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let Some(row) = self.rows.get(self.shown) else {
            return ui::named_label(t!("tools-none"))
                .text_color(muted)
                .into_any_element();
        };
        let problem = self.problem_shown();
        let mark = |field: Field, name: &'static str| {
            let why = problem.clone().filter(|(at, _)| *at == field);
            why.map(|(_, why)| Self::below(why, danger).debug_selector(move || name.into()))
        };
        let field = |label: String, control: AnyElement| {
            h_flex()
                .items_start()
                .gap(ui::space::SM)
                .child(
                    div()
                        .w(px(LABEL_WIDTH))
                        .pt(px(3.))
                        .flex_shrink_0()
                        .child(ui::named_label(label)),
                )
                .child(div().flex_1().min_w_0().child(control))
        };
        let input =
            |state: &Entity<InputState>, label: String| Input::new(state).aria_label(label).small();
        let output = |id: &'static str, label: String, to: ToolOutput, cx: &mut Context<Self>| {
            Radio::new(id)
                .label(label)
                .checked(row.tool.output == to)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(row) = this.rows.get_mut(this.shown) {
                        row.tool.output = to;
                    }
                    cx.notify();
                }))
        };
        let names = Placeholder::ALL.map(|p| p.to_string()).join("  ");
        v_flex()
            .gap(ui::space::SM)
            .child(field(
                t!("tools-name"),
                input(&self.name, t!("tools-name")).into_any_element(),
            ))
            .children(mark(Field::Name, "tools-bad-name"))
            .child(field(
                t!("tools-program"),
                h_flex()
                    .gap(ui::space::SM)
                    .child(input(&self.program, t!("tools-program")).flex_1())
                    .child(
                        Button::new("tools-browse")
                            .small()
                            .label(t!("tools-browse"))
                            .on_click(cx.listener(|this, _, w, cx| this.browse(w, cx))),
                    )
                    .into_any_element(),
            ))
            .children(mark(Field::Program, "tools-bad-program"))
            .child(field(
                t!("tools-arguments"),
                div()
                    // Here Tab leaves the field, as it does everywhere else in the window.
                    .capture_action(|_: &IndentInline, window, cx| {
                        cx.stop_propagation();
                        window.focus_next(cx);
                    })
                    .capture_action(|_: &OutdentInline, window, cx| {
                        cx.stop_propagation();
                        window.focus_prev(cx);
                    })
                    .child(
                        Textarea::new(&self.arguments)
                            .aria_label(t!("tools-arguments"))
                            .h(px(ARGUMENTS_HEIGHT)),
                    )
                    .into_any_element(),
            ))
            .children(mark(Field::Arguments, "tools-bad-arguments"))
            .child(Self::below(t!("tools-arguments-hint"), muted))
            .child(Self::below(names, muted))
            .child(Self::below(t!("tools-no-password"), muted))
            .child(field(
                t!("tools-folder"),
                input(&self.folder, t!("tools-folder")).into_any_element(),
            ))
            .children(mark(Field::Folder, "tools-bad-folder"))
            .child(Self::below(t!("tools-folder-hint"), muted))
            .child(field(
                t!("tools-output"),
                h_flex()
                    .gap(ui::space::MD)
                    .child(
                        div()
                            .debug_selector(|| "tools-output-tasks".into())
                            .child(output(
                                "tools-output-tasks",
                                t!("tools-tasks"),
                                ToolOutput::Tasks,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .debug_selector(|| "tools-output-console".into())
                            .child(output(
                                "tools-output-console",
                                t!("tools-console"),
                                ToolOutput::Console,
                                cx,
                            )),
                    )
                    .into_any_element(),
            ))
            .into_any_element()
    }

    /// Types `text` into a field; a value that is set says nothing by itself.
    #[cfg(test)]
    pub fn fill(&mut self, field: Field, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        let input = match field {
            Field::Name => &self.name,
            Field::Program => &self.program,
            Field::Folder => &self.folder,
            Field::Arguments => {
                self.arguments
                    .update(cx, |a, cx| a.set_value(text, window, cx));
                return self.typed(cx);
            }
        };
        input.update(cx, |i, cx| i.set_value(text, window, cx));
        self.typed(cx);
    }
}

impl Render for ToolsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let warning = cx.theme().warning;
        let border = cx.theme().border;
        let notes = self.notes.iter().enumerate().map(|(ix, note)| {
            div()
                .debug_selector(move || format!("tools-note-{ix}"))
                .child(
                    ui::named_label(note.clone())
                        .text_size(ui::text::SM)
                        .text_color(warning),
                )
        });
        let notes: Vec<_> = notes.collect();
        let list = self.list(cx);
        let form = self.form(cx);
        v_flex()
            .size_full()
            .px_6()
            .pb_4()
            .gap(ui::space::SM)
            .children(notes)
            .child(
                h_flex()
                    .items_start()
                    .flex_1()
                    .min_h_0()
                    .gap(ui::space::MD)
                    .child(list.pr(ui::space::SM).border_r_1().border_color(border))
                    .child(
                        div()
                            .id("tools-form")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(form),
                    ),
            )
    }
}
