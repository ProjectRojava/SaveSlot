//! The box with the shortcuts of one command: adds one by pressing it, and settles what else has it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Cancel;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, div,
};
use saveslot_core::keymap::{Area, Conflict, KeymapFile, Keys, Os, Row, Table, set, take};

use super::record::{Recorded, Recorder};
use super::{KeymapPage, inner_area_note};
use crate::i18n::t;
use crate::keymap::{CTX_SETTINGS, area_title, humanize, table_of};
use crate::ui;

/// Text commands that people cannot do without: their last shortcut goes only after a question.
const ASK_FIRST: [&str; 6] = ["Undo", "Redo", "Cut", "Copy", "Paste", "SelectAll"];

enum Step {
    Rest,
    Listening {
        recorder: Entity<Recorder>,
        _sub: Subscription,
    },
    Recorded(Keys),
    /// The change takes the last shortcut of these commands.
    Ask(KeymapFile, Vec<String>),
}

/// What a button of the box does.
#[derive(Clone)]
pub(crate) enum Choice {
    Listen,
    Rest,
    /// Makes this the draft, but asks before one of `ASK_FIRST` loses its last shortcut.
    Change(KeymapFile),
    ChangeAnyway(KeymapFile),
}

pub(crate) struct ShortcutBox {
    page: Entity<KeymapPage>,
    command: &'static str,
    area: Area,
    step: Step,
    /// The first button: Enter presses it.
    first: FocusHandle,
}

impl ShortcutBox {
    pub fn new(
        page: Entity<KeymapPage>,
        command: &'static str,
        area: Area,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            page,
            command,
            area,
            step: Step::Rest,
            first: cx.focus_handle(),
        }
    }

    /// Enter then presses the first button.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.first, cx);
    }

    fn row<'a>(&self, cx: &'a App) -> Option<&'a Row> {
        self.page.read(cx).table().row(self.command, self.area)
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        window.focus(&self.first, cx);
        cx.notify();
    }

    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let recorder = Recorder::start(cx);
        let sub = cx.subscribe_in(&recorder, window, |this, _, ev: &Recorded, window, cx| {
            this.go(Step::Recorded(ev.0.clone()), window, cx);
        });
        let step = Step::Listening {
            recorder,
            _sub: sub,
        };
        self.go(step, window, cx);
    }

    /// The draft with these keys added to the command.
    fn with(&self, keys: &Keys, cx: &App) -> KeymapFile {
        let page = self.page.read(cx);
        let mut draft = page.draft().clone();
        if let Some(row) = self.row(cx) {
            let mut all = row.keys.clone();
            all.push(keys.clone());
            set(
                &mut draft.entries,
                page.table(),
                self.command,
                self.area,
                all,
            );
        }
        draft
    }

    /// The command that has these keys in the same area.
    fn holder<'a>(&self, keys: &Keys, cx: &'a App) -> Option<&'a Row> {
        let rows = self.page.read(cx).table().rows();
        rows.iter()
            .find(|r| r.area == self.area && r.keys.contains(keys))
    }

    /// The keys that this command and another entry of the file both want here, with the command
    /// that has them and the one that does not.
    fn clashes(&self, cx: &App) -> Vec<(Keys, &'static str, &'static str)> {
        let all = self.page.read(cx).table().conflicts().iter();
        all.filter_map(|c| match c {
            Conflict::Same {
                keys,
                area,
                winner,
                loser,
            } if *area == self.area && [*winner, *loser].contains(&self.command) => {
                Some((keys.clone(), *winner, *loser))
            }
            _ => None,
        })
        .collect()
    }

    /// The two ways out of each clash: the keys go to this command, or the other entry loses them.
    fn ways_out(&self, cx: &App) -> Vec<(String, Choice)> {
        let page = self.page.read(cx);
        let mut all = Vec::new();
        for (keys, winner, loser) in self.clashes(cx) {
            if loser == self.command {
                let mut next = page.draft().clone();
                take(
                    &mut next.entries,
                    page.table(),
                    &keys,
                    (winner, self.area),
                    (loser, self.area),
                );
                let label = t!("keymap-take", command = humanize(winner));
                all.push((label, Choice::Change(next)));
            }
            if let Some(row) = page.table().row(loser, self.area) {
                let mut next = page.draft().clone();
                let left = row.keys.clone();
                set(&mut next.entries, page.table(), loser, self.area, left);
                let label = t!(
                    "keymap-remove-from",
                    keys = keys.to_string(),
                    command = humanize(loser)
                );
                all.push((label, Choice::Change(next)));
            }
        }
        all
    }

    pub fn notes(&self, cx: &App) -> Vec<String> {
        let keys = match &self.step {
            Step::Rest => {
                let clashes = self.clashes(cx).into_iter();
                return clashes
                    .map(|(keys, winner, loser)| {
                        if loser == self.command {
                            same_area_note(&keys, winner, self.area)
                        } else {
                            t!(
                                "keymap-also-set",
                                keys = keys.to_string(),
                                command = humanize(loser)
                            )
                        }
                    })
                    .collect();
            }
            Step::Listening { recorder, .. } => {
                let so_far = recorder.read(cx).so_far();
                return vec![so_far.map_or_else(
                    || t!("keymap-listening"),
                    |keys| t!("keymap-listening-more", keys = keys),
                )];
            }
            Step::Ask(_, names) => {
                return names
                    .iter()
                    .map(|name| t!("keymap-ask-last", command = name.as_str()))
                    .collect();
            }
            Step::Recorded(keys) => keys,
        };
        let text = keys.to_string();
        let mut notes = Vec::new();
        if let Some(why) = self.area.refusal(keys) {
            notes.push(format!("{why}."));
            return notes;
        }
        if keys.is_taken_by_system(Os::current()) {
            notes.push(t!("keymap-system", keys = text.as_str()));
        }
        if let Some(row) = self.holder(keys, cx) {
            notes.push(if row.command.name == self.command {
                t!("keymap-has-it", keys = text.as_str())
            } else {
                same_area_note(keys, row.command.name, row.area)
            });
            return notes;
        }
        let after = table_of(&self.with(keys, cx));
        for (_, inner) in self.further_in(&after, keys) {
            notes.push(inner_area_note(keys, inner));
        }
        for (taken, outer) in after.hides(self.command, self.area) {
            if taken == *keys {
                notes.push(t!(
                    "keymap-outer-area",
                    keys = text.as_str(),
                    command = humanize(outer.command.name),
                    area = area_title(outer.area)
                ));
            }
        }
        for conflict in after.conflicts() {
            if let Conflict::Waits { short, long } = conflict
                && (short == keys || long == keys)
            {
                notes.push(t!(
                    "keymap-waits",
                    short = short.to_string(),
                    long = long.to_string()
                ));
            }
        }
        notes
    }

    /// The commands of inner areas that would take these keys from the command.
    fn further_in<'a>(&self, after: &'a Table, keys: &Keys) -> Vec<(Keys, &'a Row)> {
        let mut found = after.hidden_by(self.command, self.area);
        found.retain(|(k, _)| k == keys);
        found
    }

    /// The buttons, the one for Enter first.
    pub fn choices(&self, cx: &App) -> Vec<(String, Choice)> {
        let cancel = (t!("settings-cancel"), Choice::Rest);
        let other = (t!("keymap-other-keys"), Choice::Listen);
        let keys = match &self.step {
            Step::Rest => {
                let mut all = vec![(t!("keymap-add"), Choice::Listen)];
                all.extend(self.ways_out(cx));
                return all;
            }
            Step::Listening { .. } => return vec![cancel],
            Step::Ask(next, _) => {
                return vec![
                    (t!("keymap-ask-keep"), Choice::Rest),
                    (t!("keymap-ask-go-on"), Choice::ChangeAnyway(next.clone())),
                ];
            }
            Step::Recorded(keys) => keys,
        };
        if self.area.refusal(keys).is_some() {
            return vec![other, cancel];
        }
        let page = self.page.read(cx);
        if let Some(row) = self.holder(keys, cx) {
            if row.command.name == self.command {
                return vec![other, cancel];
            }
            let mut next = page.draft().clone();
            take(
                &mut next.entries,
                page.table(),
                keys,
                (row.command.name, row.area),
                (self.command, self.area),
            );
            let take_it = t!("keymap-take", command = humanize(row.command.name));
            return vec![other, (take_it, Choice::Change(next)), cancel];
        }
        let next = self.with(keys, cx);
        let after = table_of(&next);
        let mut all = vec![(
            t!("keymap-use", keys = keys.to_string()),
            Choice::Change(next.clone()),
        )];
        for (_, inner) in self.further_in(&after, keys) {
            let mut next = next.clone();
            let left = inner.keys.iter().filter(|k| *k != keys).cloned().collect();
            set(
                &mut next.entries,
                page.table(),
                inner.command.name,
                inner.area,
                left,
            );
            all.push((
                t!(
                    "keymap-use-and-remove",
                    command = humanize(inner.command.name)
                ),
                Choice::Change(next),
            ));
        }
        all.extend([other, cancel]);
        all
    }

    pub fn choose(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, choice)) = self.choices(cx).into_iter().nth(ix) else {
            return;
        };
        match choice {
            Choice::Listen => self.listen(window, cx),
            Choice::Rest => self.go(Step::Rest, window, cx),
            Choice::Change(next) => {
                self.change(next, cx);
                window.focus(&self.first, cx);
            }
            Choice::ChangeAnyway(next) => {
                self.page.update(cx, |p, cx| p.set_draft(next, cx));
                self.go(Step::Rest, window, cx);
            }
        }
    }

    pub fn remove(&mut self, keys: &Keys, cx: &mut Context<Self>) {
        let page = self.page.read(cx);
        let Some(row) = self.row(cx) else {
            return;
        };
        let mut next = page.draft().clone();
        let left = row.keys.iter().filter(|k| *k != keys).cloned().collect();
        set(
            &mut next.entries,
            page.table(),
            self.command,
            self.area,
            left,
        );
        self.change(next, cx);
    }

    fn change(&mut self, next: KeymapFile, cx: &mut Context<Self>) {
        let before = self.page.read(cx).table();
        let after = table_of(&next);
        let losing: Vec<String> = ASK_FIRST
            .iter()
            .filter_map(|name| {
                let had = before.row(name, Area::Text)?;
                let has = after.row(name, Area::Text)?;
                (!had.keys.is_empty() && has.keys.is_empty()).then(|| humanize(name))
            })
            .collect();
        self.step = if losing.is_empty() {
            self.page.update(cx, |p, cx| p.set_draft(next, cx));
            Step::Rest
        } else {
            Step::Ask(next, losing)
        };
        cx.notify();
    }

    fn released(&self, cx: &mut Context<Self>) {
        if let Step::Listening { recorder, .. } = &self.step {
            recorder.update(cx, |r, _| r.released());
        }
    }

    #[cfg(test)]
    pub fn recorded_for_test(&self) -> Option<String> {
        match &self.step {
            Step::Recorded(keys) => Some(keys.to_string()),
            _ => None,
        }
    }
}

fn same_area_note(keys: &Keys, command: &str, area: Area) -> String {
    t!(
        "keymap-same-area",
        keys = keys.to_string(),
        command = humanize(command),
        area = area_title(area)
    )
}

impl Render for ShortcutBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = self.row(cx).map(|r| r.keys.clone()).unwrap_or_default();
        let none = keys.is_empty().then(|| ui::caption(t!("keymap-none"), cx));
        let list =
            v_flex()
                .gap(ui::space::XS)
                .children(none)
                .children(keys.into_iter().enumerate().map(|(ix, keys)| {
                    let label = t!("keymap-remove", keys = keys.to_string());
                    h_flex()
                        .gap(ui::space::MD)
                        .items_center()
                        .child(div().flex_1().child(ui::named_label(keys.to_string())))
                        .child(
                            ui::icon_button(
                                ("keymap-remove", ix),
                                gpui_kit::assets::IconName::X,
                                label,
                            )
                            .xsmall()
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.remove(&keys, cx);
                                    // This button is gone.
                                    window.focus(&this.first, cx);
                                },
                            )),
                        )
                }));
        let notes = self.notes(cx);
        let recorded = match &self.step {
            Step::Recorded(keys) => Some(ui::named_label(keys.to_string())),
            _ => None,
        };
        let choices = self.choices(cx).into_iter().enumerate();
        let buttons = h_flex()
            .gap(ui::space::SM)
            .flex_wrap()
            .children(choices.map(|(ix, (label, _))| {
                let button = Button::new(("keymap-choice", ix)).small().label(label);
                let button = if ix == 0 {
                    button.primary().track_focus(&self.first)
                } else {
                    button.outline()
                };
                button.on_click(cx.listener(move |this, _, window, cx| this.choose(ix, window, cx)))
            }));
        v_flex()
            .key_context(CTX_SETTINGS)
            .gap(ui::space::MD)
            // Escape first ends the step, and only then closes the box.
            .on_action(cx.listener(|this, _: &Cancel, window, cx| match this.step {
                Step::Rest => cx.propagate(),
                _ => this.go(Step::Rest, window, cx),
            }))
            .capture_key_up(cx.listener(|this, _, _, cx| this.released(cx)))
            .on_modifiers_changed(cx.listener(|this, _, _, cx| this.released(cx)))
            .child(ui::caption(area_title(self.area), cx))
            .child(list)
            .children(recorded)
            .children(notes.into_iter().map(ui::named_label))
            .child(buttons)
    }
}
