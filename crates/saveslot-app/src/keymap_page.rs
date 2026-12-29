//! The Keymap page of the Settings window: finds, chooses and resets shortcuts. It changes a draft
//! of the user's keymap; `save` puts what changed into the file as it is by then, and in use.

mod record;
mod shortcut_box;

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, Role,
    ScrollStrategy, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use saveslot_core::keymap::{
    Area, Conflict, Entry, KeymapFile, Keys, Os, Preset, Row, Source, Table, set,
};
use saveslot_store::StoreError;

use crate::i18n::t;
use crate::keymap::{self, CATALOGUE, area_title, humanize, table_of};
use crate::notify::{Notice, Severity, notify};
use crate::settings_view::{Page, SettingsView};
use crate::state::AppState;
use crate::ui;

#[cfg(test)]
pub(crate) use record::PAUSE;
use record::{Recorded, Recorder};
pub(crate) use shortcut_box::ShortcutBox;

const ROW_HEIGHT: f32 = 36.;
/// Of the column with the commands; the shortcuts start after it.
const COMMAND_WIDTH: f32 = 270.;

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
    /// Listens for the keys to search for.
    pressing: Option<(Entity<Recorder>, Subscription)>,
    /// Only what these keys run is listed.
    pressed: Option<Keys>,
    lines: Vec<Line>,
    /// The line that Enter opens.
    chosen: usize,
    list_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl KeymapPage {
    /// Reads the file again, so that an edit by hand counts from the moment Settings opens.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.global::<AppState>().store.clone();
        let loaded = store.load_keymap(Os::current(), &CATALOGUE);
        let draft = if let Some(why) = &loaded.notice {
            // The shortcuts in use stay, as changes that a save would write down again.
            let title = t!("keymap-notice-title");
            notify(window, cx, Notice::new(Severity::Warning, title, why));
            keymap::file(cx).clone()
        } else {
            if loaded.file != *keymap::file(cx) {
                keymap::install(&loaded.file, cx);
            }
            loaded.file.clone()
        };
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("keymap-search")));
        let sub = cx.subscribe(&search, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.refresh(cx);
            }
        });
        let mut this = Self {
            table: table_of(&draft),
            draft,
            base: loaded.file,
            notice: loaded.notice,
            search,
            changed_only: false,
            pressing: None,
            pressed: None,
            lines: Vec::new(),
            chosen: 0,
            list_focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            _subs: vec![sub],
        };
        this.refresh(cx);
        this
    }

    pub fn draft(&self) -> &KeymapFile {
        &self.draft
    }

    /// The shortcuts the draft makes.
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// Opens the box with the shortcuts of a command.
    pub fn edit(
        &mut self,
        command: &str,
        area: Area,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ShortcutBox>> {
        let row = self.table.row(command, area)?;
        let (command, name) = (row.command.name, title(row));
        let page = cx.entity();
        let view = cx.new(|cx| ShortcutBox::new(page, command, area, cx));
        let shown = view.clone();
        window.open_dialog(cx, move |d, _, _| {
            d.title(name.clone()).w(px(500.)).child(shown.clone())
        });
        // The dialog has taken the focus, and gives it back to the list when it closes.
        view.update(cx, |b, cx| b.focus(window, cx));
        Some(view)
    }

    /// Listens for keys and then lists what they run; pressed again, it stops.
    pub fn search_by_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pressing.take().is_some() {
            cx.notify();
            return;
        }
        let recorder = Recorder::start(cx);
        let sub = cx.subscribe_in(&recorder, window, |this, _, ev: &Recorded, _, cx| {
            this.pressing = None;
            this.pressed = Some(ev.0.clone());
            this.refresh(cx);
        });
        self.pressing = Some((recorder, sub));
        cx.notify();
    }

    /// Gives the keys back when the page is left.
    pub fn stop_listening(&mut self) {
        self.pressing = None;
    }

    pub fn clear_keys(&mut self, cx: &mut Context<Self>) {
        self.pressed = None;
        self.refresh(cx);
    }

    fn released(&self, cx: &mut Context<Self>) {
        if let Some((recorder, _)) = &self.pressing {
            recorder.update(cx, |r, _| r.released());
        }
    }

    pub fn list_focused(&self, window: &Window) -> bool {
        self.list_focus.is_focused(window)
    }

    fn chosen_row(&self) -> Option<&Row> {
        match self.lines.get(self.chosen)? {
            Line::Command(ix) => self.table.rows().get(*ix),
            _ => None,
        }
    }

    /// Chooses the next line with a command, `by` lines on or back.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let mut ix = self.chosen;
        while let Some(next) = ix.checked_add_signed(by).filter(|i| *i < self.lines.len()) {
            ix = next;
            if matches!(self.lines[ix], Line::Command(_)) {
                self.chosen = ix;
                self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
                cx.notify();
                return;
            }
        }
    }

    fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.chosen_row() {
            let (command, area) = (row.command.name, row.area);
            self.edit(command, area, window, cx);
        }
    }

    fn list_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list_focused(window) {
            return;
        }
        match ev.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "enter" | "space" => self.open_chosen(window, cx),
            _ => return,
        }
        cx.stop_propagation();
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

    /// Whether the command and another entry of the file want the same keys in the same area.
    fn in_conflict(&self, row: &Row) -> bool {
        self.table.conflicts().iter().any(|c| {
            matches!(c, Conflict::Same { area, winner, loser, .. }
                if *area == row.area && [*winner, *loser].contains(&row.command.name))
        })
    }

    fn conflicts(&self) -> usize {
        let all = self.table.conflicts().iter();
        all.filter(|c| matches!(c, Conflict::Same { .. })).count()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.lines = match &self.pressed {
            Some(keys) => lines_for(&self.table, keys),
            None => lines(&self.table, &self.draft, &query, self.changed_only),
        };
        if !matches!(self.lines.get(self.chosen), Some(Line::Command(_))) {
            let first = self
                .lines
                .iter()
                .position(|l| matches!(l, Line::Command(_)));
            self.chosen = first.unwrap_or(0);
        }
        cx.notify();
    }

    /// What the line says besides the keys: which command has a key it would have, or takes one
    /// of its keys further in.
    fn note(&self, row: &Row) -> Option<String> {
        if let Some((keys, winner)) = row.lost.first() {
            return Some(t!(
                "keymap-taken",
                keys = keys.to_string(),
                command = humanize(winner)
            ));
        }
        let hidden = self.table.hidden_by(row.command.name, row.area);
        let (keys, inner) = hidden.first()?;
        Some(inner_area_note(keys, inner))
    }

    fn render_line(&self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let chosen = ix == self.chosen && self.list_focused(window);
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
        let query = self.query(cx);
        let command = |name: String| {
            div()
                .w(px(COMMAND_WIDTH))
                .flex_shrink_0()
                .truncate()
                .child(marked(name, &query, cx))
        };
        let line = match self.lines.get(ix) {
            None => line,
            Some(Line::Head(title)) => line
                .bg(cx.theme().popover)
                .child(ui::named_label(title.clone()).font_weight(FontWeight::SEMIBOLD)),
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
                let spoken = match keys.is_empty() {
                    true => t!("keymap-none"),
                    false => keys.join(", "),
                };
                let shown = match row.keys.is_empty() {
                    true => h_flex().child(ui::caption(t!("keymap-none"), cx)),
                    false => shortcuts(&row.keys, cx),
                };
                let changed = row.source == Source::User;
                let note = div()
                    .id(("keymap-note", ix))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .when_some(self.note(row), |el, note| {
                        let full = note.clone();
                        el.child(note)
                            .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
                    });
                let label = format!("{}, {}: {spoken}", title(row), area_title(area));
                line.role(Role::ListItem)
                    .aria_label(label)
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .when(chosen, |d| {
                        d.bg(cx.theme().list_active).aria_active_descendant()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.chosen = ix;
                        window.focus(&this.list_focus, cx);
                        this.open_chosen(window, cx);
                    }))
                    .child(command(title(row)))
                    .child(shown)
                    .child(note)
                    .when(self.in_conflict(row), |d| {
                        d.child(ui::badge(t!("keymap-conflict"), cx.theme().warning, cx))
                    })
                    .when(changed, |d| {
                        d.child(ui::badge(t!("keymap-changed"), cx.theme().primary, cx))
                            .child(
                                ui::icon_button(
                                    ("keymap-reset", ix),
                                    IconName::Undo2,
                                    t!("keymap-reset", command = humanize(name)),
                                )
                                .xsmall()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        // The line under it would open.
                                        cx.stop_propagation();
                                        this.reset(name, area, cx)
                                    },
                                )),
                            )
                    })
                    // The whole line opens the box; this says so.
                    .child(
                        Icon::new(IconName::Pencil)
                            .size_3()
                            .flex_shrink_0()
                            .text_color(muted),
                    )
            }
        };
        line.border_b_1()
            .border_color(crate::theme::edge(border, 0.4, cx))
            .into_any_element()
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    /// What the list is of, once it is not of everything.
    fn found(&self, cx: &App) -> Option<String> {
        let query = self.search.read(cx).value().trim().to_owned();
        let is_command = |l: &&Line| matches!(l, Line::Command(_) | Line::Fixed(..));
        let count = self.lines.iter().filter(is_command).count();
        match &self.pressed {
            Some(keys) => Some(t!(
                "keymap-found-keys",
                count = count,
                keys = keys.to_string()
            )),
            None if !query.is_empty() => Some(t!("keymap-found", count = count, query = query)),
            None => None,
        }
    }

    /// The search: a field for words, or in its place the keys that are pressed.
    fn search_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (primary, muted) = (theme.primary, theme.muted_foreground);
        let (keys, prompt) = match (&self.pressing, &self.pressed) {
            (Some((recorder, _)), _) => {
                (recorder.read(cx).so_far(), Some(t!("keymap-press-prompt")))
            }
            (None, Some(keys)) => (Some(keys.clone()), None),
            (None, None) => {
                return Input::new(&self.search)
                    .small()
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).size_3().text_color(muted))
                    .into_any_element();
            }
        };
        let prompt = prompt.filter(|_| keys.is_none());
        h_flex()
            .debug_selector(|| "keymap-pressed".into())
            .w_full()
            .h(px(26.))
            .px(ui::space::SM)
            .gap(ui::space::SM)
            .border_1()
            .border_color(primary)
            .rounded(ui::radius(cx))
            .bg(cx.theme().background)
            .child(Icon::new(IconName::Keyboard).size_4().text_color(primary))
            .children(keys.map(|keys| ui::key_caps(&keys, cx)))
            .children(prompt.map(|p| ui::caption(p, cx)))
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

    #[cfg(test)]
    pub fn chosen_for_test(&self) -> Option<(&'static str, Area)> {
        self.chosen_row().map(|r| (r.command.name, r.area))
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
                    let note = self
                        .note(row)
                        .map_or_else(String::new, |n| format!(" ({n})"));
                    let mark = if self.in_conflict(row) {
                        " [conflict]"
                    } else {
                        ""
                    };
                    format!("{}: {}{note}{mark}", title(row), keys.join(", "))
                }
            })
            .collect()
    }
}

/// The shortcuts of one command, as key caps.
fn shortcuts(all: &[Keys], cx: &App) -> gpui_kit::Div {
    let all = all.iter().enumerate();
    h_flex()
        .flex_shrink_0()
        .gap(ui::space::SM)
        .children(all.map(|(i, keys)| {
            h_flex()
                .gap(ui::space::SM)
                .when(i > 0, |el| el.child(ui::caption(t!("keymap-or"), cx)))
                .child(ui::key_caps(keys, cx))
        }))
}

/// `text` with the place that `query` (in small letters) was found at made to stand out.
fn marked(text: String, query: &str, cx: &App) -> StyledText {
    // Only ASCII changes its case here, so that the place is one in `text` too.
    let place = (!query.is_empty())
        .then(|| text.to_ascii_lowercase().find(query))
        .flatten();
    let mark = HighlightStyle {
        background_color: Some(crate::theme::tint(cx.theme().primary, 0.30, cx)),
        ..HighlightStyle::default()
    };
    let marks = place.map(|start| (start..start + query.len(), mark));
    StyledText::new(text).with_highlights(marks)
}

/// That a command of an inner area has the keys while one is there.
fn inner_area_note(keys: &Keys, inner: &Row) -> String {
    t!(
        "keymap-inner-area",
        keys = keys.to_string(),
        command = humanize(inner.command.name),
        area = area_title(inner.area)
    )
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

/// What the keys run, each under its area, the innermost first.
fn lines_for(table: &Table, keys: &Keys) -> Vec<Line> {
    let mut out = Vec::new();
    for found in table.runs(keys) {
        let place = table.rows().iter().position(|r| std::ptr::eq(r, found));
        if let Some(ix) = place {
            out.push(Line::Head(area_title(found.area).to_owned()));
            out.push(Line::Command(ix));
        }
    }
    out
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
        let presets = Preset::ALL.map(|preset| {
            ui::segment(
                ("keymap-preset", preset as usize),
                preset_title(preset),
                self.draft.preset == preset,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.choose_preset(preset, cx)))
        });
        let presets = h_flex()
            .gap(ui::space::MD)
            .child(ui::named_label(t!("keymap-preset")))
            .child(ui::segments(presets, cx))
            .child(ui::spacer())
            .child(ui::caption(counts.join(" · "), cx))
            .child(
                Button::new("keymap-reset-all")
                    .small()
                    .outline()
                    .label(t!("keymap-reset-all"))
                    .disabled(!self.has_own())
                    .on_click(cx.listener(|this, _, _, cx| this.reset_all(cx))),
            );
        let by_keys = self.pressing.is_some() || self.pressed.is_some();
        let tools = h_flex()
            .gap(ui::space::MD)
            .items_center()
            .child(div().flex_1().min_w_0().child(self.search_field(cx)))
            .child(
                Button::new("keymap-press")
                    .small()
                    .outline()
                    .icon(match by_keys {
                        true => IconName::X,
                        false => IconName::Keyboard,
                    })
                    .label(match by_keys {
                        true => t!("keymap-press-stop"),
                        false => t!("keymap-press"),
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.pressed.is_some() {
                            this.clear_keys(cx);
                        } else {
                            this.search_by_keys(window, cx);
                        }
                    })),
            )
            .child(
                Switch::new("keymap-changed-only")
                    .checked(self.changed_only)
                    .label(t!("keymap-changed-only"))
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.changed_only = *on;
                        this.refresh(cx);
                    })),
            );
        let columns = ui::panel_head(cx)
            .gap(ui::space::MD)
            .child(
                div()
                    .w(px(COMMAND_WIDTH))
                    .flex_shrink_0()
                    .child(t!("keymap-column-command")),
            )
            .child(div().flex_1().child(t!("keymap-column-keys")))
            .children(self.found(cx));
        let count = self.lines.len();
        let list = uniform_list(
            "keymap-list",
            count,
            cx.processor(|this, range: Range<usize>, window, cx| {
                range
                    .map(|ix| this.render_line(ix, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .size_full()
            .capture_key_up(cx.listener(|this, _, _, cx| this.released(cx)))
            .on_modifiers_changed(cx.listener(|this, _, _, cx| this.released(cx)))
            .px_6()
            .pb_4()
            .gap(ui::space::MD)
            .child(presets)
            .child(tools)
            .children(self.notice.clone().map(|n| ui::caption(n, cx)))
            .child(
                ui::panel(cx)
                    .id("keymap-commands")
                    .role(Role::List)
                    .aria_label(t!("settings-cat-keymap"))
                    .track_focus(&self.list_focus)
                    .on_key_down(cx.listener(Self::list_key))
                    .flex_1()
                    .min_h_0()
                    .bg(cx.theme().background)
                    .child(columns)
                    .child(match count {
                        0 => ui::empty_state(
                            t!("keymap-nothing"),
                            t!("keymap-nothing-hint"),
                            Vec::new(),
                            cx,
                        )
                        .into_any_element(),
                        _ => div().flex_1().min_h_0().child(list).into_any_element(),
                    }),
            )
    }
}

/// Opens Settings on the Keymap page.
pub fn open_keymap(window: &mut Window, cx: &mut App) -> Entity<SettingsView> {
    crate::settings_view::open_settings_page(Page::Keymap, window, cx)
}
