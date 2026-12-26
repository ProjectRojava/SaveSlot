//! The Keymap page of the Settings window: finds, chooses and resets shortcuts. It changes a draft
//! of the user's keymap; `save` puts what changed into the file as it is by then, and in use.

use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Subscription, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use saveslot_core::keymap::{
    Area, Conflict, Entry, KeymapFile, Os, Preset, Row, Source, Table, set,
};
use saveslot_store::StoreError;

use crate::i18n::t;
use crate::keymap::{self, CATALOGUE, area_title, humanize, table_of};
use crate::state::AppState;
use crate::ui;

const ROW_HEIGHT: f32 = 32.;

/// One line of the list. All are of one height, because only those in view are drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Line {
    Head(String),
    /// The row of the table at this place.
    Command(usize),
    /// Keys of a text field that cannot be changed, and what they do.
    Fixed(String, String),
    /// Something in the file that has no effect.
    Problem(String),
}

pub struct KeymapPage {
    /// The user's keymap when the page read it.
    base: KeymapFile,
    draft: KeymapFile,
    /// What the draft makes.
    table: Table,
    /// Why the file could not be used.
    notice: Option<String>,
    search: Entity<InputState>,
    changed_only: bool,
    lines: Vec<Line>,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl KeymapPage {
    /// Reads the file again, so that an edit by hand counts from the moment Settings opens.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.global::<AppState>().store.clone();
        let loaded = store.load_keymap(Os::current(), &CATALOGUE);
        if loaded.file != *keymap::file(cx) {
            keymap::install(&loaded.file, cx);
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("keymap-search")));
        let sub = cx.subscribe(&search, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.refresh(cx);
            }
        });
        let mut this = Self {
            table: table_of(&loaded.file),
            draft: loaded.file.clone(),
            base: loaded.file,
            notice: loaded.notice,
            search,
            changed_only: false,
            lines: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _subs: vec![sub],
        };
        this.refresh(cx);
        this
    }

    pub fn draft(&self) -> &KeymapFile {
        &self.draft
    }

    /// How many things a save would change.
    pub fn changed(&self) -> usize {
        let (gone, new) = self.difference();
        // A changed entry is new, and only one without a successor is gone.
        usize::from(self.draft.preset != self.base.preset) + gone.len() + new.len()
    }

    /// Whether the user has shortcuts of their own.
    pub fn has_own(&self) -> bool {
        !self.draft.entries.is_empty()
    }

    /// The entries of the file that the draft no longer has, and those it adds or changes.
    fn difference(&self) -> (Vec<Entry>, Vec<Entry>) {
        let gone = self.base.entries.iter().filter(|e| {
            !self
                .draft
                .entries
                .iter()
                .any(|d| (d.command, d.area) == (e.command, e.area))
        });
        let new = self
            .draft
            .entries
            .iter()
            .filter(|e| !self.base.entries.contains(e));
        (gone.cloned().collect(), new.cloned().collect())
    }

    /// Saves what changed and makes it the keymap in use.
    pub fn save(&mut self, cx: &mut Context<Self>) -> Result<(), StoreError> {
        if self.changed() == 0 {
            return Ok(());
        }
        let (gone, new) = self.difference();
        let preset = (self.draft.preset != self.base.preset).then_some(self.draft.preset);
        let store = cx.global::<AppState>().store.clone();
        let file = store.change_keymap(Os::current(), &CATALOGUE, |file| {
            if let Some(preset) = preset {
                file.preset = preset;
            }
            file.entries.retain(|e| {
                !gone
                    .iter()
                    .any(|g| (g.command, g.area) == (e.command, e.area))
            });
            for entry in new {
                let old = file
                    .entries
                    .iter_mut()
                    .find(|e| (e.command, e.area) == (entry.command, entry.area));
                match old {
                    Some(old) => *old = entry,
                    None => file.entries.push(entry),
                }
            }
        })?;
        keymap::install(&file, cx);
        self.base = file.clone();
        self.set_draft(file, cx);
        Ok(())
    }

    fn set_draft(&mut self, draft: KeymapFile, cx: &mut Context<Self>) {
        self.table = table_of(&draft);
        self.draft = draft;
        self.refresh(cx);
    }

    pub fn choose_preset(&mut self, preset: Preset, cx: &mut Context<Self>) {
        let mut draft = self.draft.clone();
        draft.preset = preset;
        self.set_draft(draft, cx);
    }

    /// One command back to what the keymap says.
    pub fn reset(&mut self, command: &str, area: Area, cx: &mut Context<Self>) {
        let mut draft = self.draft.clone();
        let shipped = self.table.shipped(command, area).to_vec();
        set(&mut draft.entries, &self.table, command, area, shipped);
        self.set_draft(draft, cx);
    }

    pub fn reset_all(&mut self, cx: &mut Context<Self>) {
        let mut draft = self.draft.clone();
        draft.entries.clear();
        self.set_draft(draft, cx);
    }

    /// Whether another entry of the file has one of the command's keys in the same area.
    fn in_conflict(&self, row: &Row) -> bool {
        self.table.conflicts().iter().any(|c| {
            matches!(c, Conflict::Same { area, loser, .. }
                if *area == row.area && *loser == row.command.name)
        })
    }

    fn conflicts(&self) -> usize {
        let rows = self.table.rows().iter();
        rows.filter(|r| self.in_conflict(r)).count()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.lines = lines(&self.table, &self.draft, &query, self.changed_only);
        cx.notify();
    }

    /// What the line says besides the keys: which command has a key it would have.
    fn note(row: &Row) -> Option<String> {
        let (keys, winner) = row.lost.first()?;
        Some(t!(
            "keymap-taken",
            keys = keys.to_string(),
            command = humanize(winner)
        ))
    }

    fn render_line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let line = h_flex()
            .id(("keymap-line", ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px(ui::space::MD)
            .gap(ui::space::MD)
            .items_center()
            .text_size(ui::text::MD);
        let command = |name: String| div().w(px(280.)).flex_shrink_0().truncate().child(name);
        let line = match self.lines.get(ix) {
            None => line,
            Some(Line::Head(title)) => {
                line.child(ui::caption(title.clone(), cx).font_weight(FontWeight::SEMIBOLD))
            }
            Some(Line::Problem(text)) => line.child(div().truncate().child(text.clone())),
            Some(Line::Fixed(what, keys)) => line
                .child(command(what.clone()))
                .child(div().flex_1().truncate().child(keys.clone()))
                .child(ui::caption(t!("keymap-fixed"), cx)),
            Some(Line::Command(row)) => {
                let Some(row) = self.table.rows().get(*row) else {
                    return line.into_any_element();
                };
                let (name, area) = (row.command.name, row.area);
                let keys: Vec<String> = row.keys.iter().map(ToString::to_string).collect();
                let keys = if keys.is_empty() {
                    t!("keymap-none")
                } else {
                    keys.join("   ")
                };
                let changed = row.source == Source::User;
                line.child(command(title(row)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .when(row.keys.is_empty(), |d| d.text_color(muted))
                            .child(keys),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text::SM)
                            .text_color(muted)
                            .children(Self::note(row)),
                    )
                    .when(self.in_conflict(row), |d| {
                        d.child(ui::badge(t!("keymap-conflict"), cx.theme().warning, cx))
                    })
                    .when(changed, |d| {
                        d.child(ui::caption(t!("keymap-changed"), cx)).child(
                            ui::icon_button(
                                ("keymap-reset", ix),
                                gpui_kit::assets::IconName::Undo2,
                                t!("keymap-reset", command = humanize(name)),
                            )
                            .xsmall()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reset(name, area, cx)),
                            ),
                        )
                    })
            }
        };
        line.border_b_1()
            .border_color(border.opacity(0.4))
            .into_any_element()
    }

    #[cfg(test)]
    pub fn search_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |s, cx| s.set_value(text.to_owned(), window, cx));
        self.refresh(cx);
    }

    #[cfg(test)]
    pub fn changed_only_for_test(&mut self, on: bool, cx: &mut Context<Self>) {
        self.changed_only = on;
        self.refresh(cx);
    }

    /// Each line as text: command, keys, note.
    #[cfg(test)]
    pub fn lines_for_test(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|line| match line {
                Line::Head(title) => format!("# {title}"),
                Line::Problem(text) => format!("! {text}"),
                Line::Fixed(what, keys) => format!("{what}: {keys} [fixed]"),
                Line::Command(ix) => {
                    let row = &self.table.rows()[*ix];
                    let keys: Vec<String> = row.keys.iter().map(ToString::to_string).collect();
                    let note = Self::note(row).map_or_else(String::new, |n| format!(" ({n})"));
                    format!("{}: {}{note}", title(row), keys.join(", "))
                }
            })
            .collect()
    }
}

/// What the row does, in the words of the shortcut overview.
fn title(row: &Row) -> String {
    let places = row.command.places;
    let help = places.iter().find(|(area, _)| *area == row.area);
    help.map_or_else(
        || humanize(row.command.name),
        |(_, help)| (*help).to_owned(),
    )
}

/// The list for a search: what the file has wrong, then the areas with their commands.
fn lines(table: &Table, draft: &KeymapFile, query: &str, changed_only: bool) -> Vec<Line> {
    let mut out = Vec::new();
    if !draft.skipped.is_empty() && query.is_empty() {
        out.push(Line::Head(t!("keymap-problems")));
        out.extend(draft.skipped.iter().map(|s| Line::Problem(s.to_string())));
    }
    for area in Area::ALL {
        let matches = |text: &str| text.to_lowercase().contains(query);
        let mut found: Vec<Line> = table
            .rows()
            .iter()
            .enumerate()
            .filter(|(_, r)| r.area == area)
            .filter(|(_, r)| !changed_only || r.source == Source::User)
            .filter(|(_, r)| {
                matches(&title(r))
                    || matches(&humanize(r.command.name))
                    || r.keys.iter().any(|k| matches(&k.to_string()))
            })
            .map(|(ix, _)| Line::Command(ix))
            .collect();
        if area == Area::Text && !changed_only {
            found.extend(
                fixed()
                    .into_iter()
                    .filter(|(what, keys)| matches(what) || matches(keys))
                    .map(|(what, keys)| Line::Fixed(what, keys)),
            );
        }
        if !found.is_empty() {
            out.push(Line::Head(area_title(area).to_owned()));
            out.append(&mut found);
        }
    }
    out
}

/// The keys of a text field that cannot be changed.
fn fixed() -> [(String, String); 4] {
    [
        (t!("keymap-fixed-move"), t!("keymap-fixed-move-keys")),
        (t!("keymap-fixed-delete"), "Backspace, Delete".to_owned()),
        (t!("keymap-fixed-accept"), "Enter, Esc".to_owned()),
        (t!("keymap-fixed-tab"), "Tab, Shift+Tab".to_owned()),
    ]
}

fn preset_title(preset: Preset) -> &'static str {
    match preset {
        Preset::SaveSlot => "SaveSlot",
        Preset::DataGrip => "DataGrip",
        Preset::VsCode => "VS Code",
    }
}

impl Render for KeymapPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own = self.draft.entries.len();
        let conflicts = self.conflicts();
        let mut counts = vec![t!("keymap-count-changed", count = own)];
        if conflicts > 0 {
            counts.push(t!("keymap-count-conflicts", count = conflicts));
        }
        let presets = h_flex()
            .gap(ui::space::XS)
            .children(Preset::ALL.map(|preset| {
                Button::new(("keymap-preset", preset as usize))
                    .small()
                    .outline()
                    .label(preset_title(preset))
                    .selected(self.draft.preset == preset)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_preset(preset, cx)))
            }))
            .child(div().flex_1())
            .child(ui::caption(counts.join(" · "), cx));
        let tools = h_flex()
            .gap(ui::space::MD)
            .items_center()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .child(
                Switch::new("keymap-changed-only")
                    .checked(self.changed_only)
                    .label(t!("keymap-changed-only"))
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.changed_only = *on;
                        this.refresh(cx);
                    })),
            )
            .child(
                Button::new("keymap-reset-all")
                    .small()
                    .ghost()
                    .label(t!("keymap-reset-all"))
                    .disabled(!self.has_own())
                    .on_click(cx.listener(|this, _, _, cx| this.reset_all(cx))),
            );
        let count = self.lines.len();
        let list = uniform_list(
            "keymap-list",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.map(|ix| this.render_line(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .size_full()
            .px_6()
            .pb_4()
            .gap(ui::space::MD)
            .child(presets)
            .child(tools)
            .children(self.notice.clone().map(|n| ui::caption(n, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(ui::radius(cx))
                    .bg(cx.theme().background)
                    .map(|d| match count {
                        0 => d.p(ui::space::LG).child(t!("settings-nothing-found")),
                        _ => d.child(list),
                    }),
            )
    }
}

/// Opens Settings on the Keymap page.
pub fn open_keymap(window: &mut Window, cx: &mut App) {
    crate::settings_view::open_settings_page(crate::settings_view::Page::Keymap, window, cx);
}
