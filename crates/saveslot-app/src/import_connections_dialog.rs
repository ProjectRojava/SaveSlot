//! Importing the connections of DBeaver, DataGrip and Beekeeper Studio (ADR-102): what was found,
//! what the user takes of it, and what was left out. What can be saved is decided in
//! `saveslot_core::foreign`; the connection list saves it.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::EnvTag;
use saveslot_core::foreign::{
    Caution, Choice, Found, Note, Refusal, State, Tool, Verdict, first_choices, review,
};
use saveslot_store::{ForeignError, ForeignFile, ForeignRoots, find_foreign, read_foreign};

use crate::connection_manager::ConnectionManager;
use crate::i18n::t;
use crate::keymap::CTX_SETTINGS;
use crate::ui;
use crate::workspace_state;

const WIDTH: f32 = 920.;
/// Room for about ten rows; more scroll.
const LIST_HEIGHT: f32 = 360.;
const MIN_LIST_HEIGHT: f32 = 90.;
/// What the dialog needs above and below the list, with every line it can have.
const AROUND_LIST: f32 = 330.;
const TICK_WIDTH: f32 = 24.;
const NAME_WIDTH: f32 = 170.;
const ADDRESS_WIDTH: f32 = 220.;
const USER_WIDTH: f32 = 140.;

/// A file in the choice of places.
#[derive(Clone)]
struct Place {
    title: SharedString,
    ix: usize,
}

impl SearchableListItem for Place {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &usize {
        &self.ix
    }
}

struct Row {
    ticked: bool,
    user: Entity<InputState>,
    _changed: Subscription,
}

struct PlaceSelect {
    state: Entity<SelectState<Vec<Place>>>,
    /// How many places it has.
    count: usize,
    _changed: Subscription,
}

pub struct ImportConnectionsDialog {
    manager: Entity<ConnectionManager>,
    /// What DataGrip means by the user's home.
    home: PathBuf,
    /// Where connections were found, and files the user chose.
    places: Vec<ForeignFile>,
    /// The one of `places` the list is from.
    shown: Option<usize>,
    place: Option<PlaceSelect>,
    /// Looks in the usual places. Files can be chosen meanwhile.
    looking: Option<Task<()>>,
    found: Vec<Found>,
    rows: Vec<Row>,
    /// One for each of `found`, against the list as it is now.
    verdicts: Vec<Verdict>,
    user_for_all: Entity<InputState>,
    /// `None` without an open workspace.
    in_workspace: Option<bool>,
    /// Why the file chosen last was not read, or why nothing was saved.
    problem: Option<String>,
    /// After the import: how many there were, and what was left out.
    report: Option<(usize, Vec<String>)>,
    /// Replaced by the next file, which stops it, so an earlier file never arrives later.
    reading: Option<Task<()>>,
    browse: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ImportConnectionsDialog {
    fn new(
        manager: Entity<ConnectionManager>,
        roots: Option<ForeignRoots>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let user_for_all =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("import-connections-user")));
        let subs = vec![
            cx.observe(&manager, |this, _, cx| this.judge(cx)),
            cx.subscribe_in(&user_for_all, window, |this, _, ev, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.use_for_all(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let home = roots.as_ref().map(|r| r.home.clone()).unwrap_or_default();
        let mut this = Self {
            manager,
            home,
            places: Vec::new(),
            shown: None,
            place: None,
            looking: None,
            found: Vec::new(),
            rows: Vec::new(),
            verdicts: Vec::new(),
            user_for_all,
            in_workspace: workspace_state::current(cx).map(|_| false),
            problem: None,
            report: None,
            reading: None,
            browse: None,
            _subs: subs,
        };
        if let Some(roots) = roots {
            this.looking = Some(cx.spawn_in(window, async move |this, cx| {
                let places = cx
                    .background_spawn(async move { find_foreign(&roots) })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    this.found_places(places, window, cx);
                })
                .ok();
            }));
        }
        this
    }

    // ---- files ---------------------------------------------------------------------------------

    fn found_places(
        &mut self,
        mut places: Vec<ForeignFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.looking = None;
        let shown = self.shown.and_then(|ix| self.places.get(ix));
        let shown = shown.map(|place| place.path.clone());
        for chosen in std::mem::take(&mut self.places) {
            if places.iter().all(|p| p.path != chosen.path) {
                places.push(chosen);
            }
        }
        self.shown = places.iter().position(|p| Some(&p.path) == shown.as_ref());
        self.places = places;
        self.offer_places(window, cx);
        // A file the user chose meanwhile stays.
        if self.shown.is_none() && self.reading.is_none() {
            self.show_place(0, window, cx);
        }
        cx.notify();
    }

    /// Read the file at `ix` of the places and show it.
    pub fn show_place(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.places.get(ix) {
            self.read(place.path.clone(), window, cx);
        }
    }

    pub(crate) fn read(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let home = self.home.clone();
        cx.notify();
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let (path, result) = cx
                .background_spawn(async move {
                    let result = read_foreign(&path, &home);
                    (path, result)
                })
                .await;
            this.update_in(cx, |this, window, cx| this.show(&path, result, window, cx))
                .ok();
        }));
    }

    fn show(
        &mut self,
        path: &Path,
        result: Result<(Tool, Vec<Found>), ForeignError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reading = None;
        self.problem = match result {
            Err(e) => Some(unread(&e)),
            Ok((_, found)) if found.is_empty() => Some(t!("import-connections-empty-file")),
            Ok((tool, found)) => {
                self.shown = self.places.iter().position(|p| p.path == path);
                if self.shown.is_none() {
                    self.shown = Some(self.places.len());
                    self.places.push(ForeignFile {
                        tool,
                        label: file_name(path),
                        path: path.to_owned(),
                    });
                }
                self.set_found(found, window, cx);
                None
            }
        };
        // Also after a failure: the choice then goes back to the file that is shown.
        self.offer_places(window, cx);
        cx.notify();
    }

    fn set_found(&mut self, found: Vec<Found>, window: &mut Window, cx: &mut Context<Self>) {
        self.rows = first_choices(&found)
            .into_iter()
            .map(|choice| {
                let user = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(t!("import-connections-user"))
                        .default_value(choice.user)
                });
                Row {
                    ticked: choice.ticked,
                    _changed: cx.subscribe(&user, |this, _, ev: &InputEvent, cx| {
                        if matches!(ev, InputEvent::Change) {
                            this.judge(cx);
                        }
                    }),
                    user,
                }
            })
            .collect();
        self.found = found;
        self.judge(cx);
    }

    /// The choice of places, on the one that is shown.
    fn offer_places(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = IndexPath::new(self.shown.unwrap_or_default());
        // Places are only ever added. The same one is kept otherwise, as it may have the focus.
        if let Some(place) = self.place.as_ref().filter(|p| p.count == self.places.len()) {
            place
                .state
                .update(cx, |s, cx| s.set_selected_index(Some(row), window, cx));
            return;
        }
        let title = |p: &ForeignFile| match p.label.as_str() {
            "" => tool_name(p.tool).to_owned(),
            label => format!("{} · {label}", tool_name(p.tool)),
        };
        let titles: Vec<String> = self.places.iter().map(title).collect();
        let items: Vec<Place> = self
            .places
            .iter()
            .zip(&titles)
            .enumerate()
            .map(|(ix, (place, title))| {
                // A project of DBeaver can have several files.
                let alone = titles.iter().filter(|t| *t == title).count() == 1;
                let title = match alone {
                    true => title.clone(),
                    false => format!("{title} · {}", file_name(&place.path)),
                };
                Place {
                    title: title.into(),
                    ix,
                }
            })
            .collect();
        let count = items.len();
        self.place = (count > 0).then(|| {
            let state = cx.new(|cx| SelectState::new(items, Some(row), window, cx));
            let changed = cx.subscribe_in(
                &state,
                window,
                |this, _, ev: &SelectEvent<Vec<Place>>, window, cx| {
                    let SelectEvent::Confirm(ix) = ev;
                    if let Some(ix) = ix {
                        this.show_place(*ix, window, cx);
                    }
                },
            );
            PlaceSelect {
                state,
                count,
                _changed: changed,
            }
        });
    }

    #[cfg(test)]
    pub fn place_for_test(&self, cx: &App) -> Option<String> {
        let ix = *self.place.as_ref()?.state.read(cx).selected_value()?;
        let place = self.places.get(ix)?;
        Some(format!("{} · {}", tool_name(place.tool), place.label))
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        self.browse = Some(cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = picked.await
                && let Some(path) = paths.pop()
            {
                this.update_in(cx, |this, window, cx| this.read(path, window, cx))
                    .ok();
            }
        }));
    }

    // ---- choices -------------------------------------------------------------------------------

    fn choices(&self, cx: &App) -> Vec<Choice> {
        self.rows
            .iter()
            .map(|row| Choice {
                ticked: row.ticked,
                user: row.user.read(cx).value().to_string(),
            })
            .collect()
    }

    /// Judge every row again: a tick, a user, the place or the connection list changed.
    fn judge(&mut self, cx: &mut Context<Self>) {
        let in_workspace = self.in_workspace == Some(true);
        let choices = self.choices(cx);
        let existing = self.manager.read(cx).saved_in(in_workspace);
        self.verdicts = review(&self.found, &choices, &existing, in_workspace);
        cx.notify();
    }

    /// The ticks that count: a row that cannot be imported is shown without its one.
    fn is_ticked(&self, ix: usize) -> bool {
        self.rows.get(ix).is_some_and(|row| row.ticked) && self.can_tick(ix)
    }

    fn can_tick(&self, ix: usize) -> bool {
        matches!(
            self.verdicts.get(ix),
            Some(Verdict::Ready | Verdict::NeedsUser)
        )
    }

    /// The ticked rows, and how many of them have no user.
    fn counts(&self) -> (usize, usize) {
        let ticked = (0..self.found.len()).filter(|ix| self.is_ticked(*ix));
        let without = |ix: &usize| self.verdicts.get(*ix) == Some(&Verdict::NeedsUser);
        (ticked.clone().count(), ticked.filter(without).count())
    }

    /// The typed user for every ticked row that has none.
    fn use_for_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user_for_all.read(cx).value().trim().to_owned();
        if user.is_empty() {
            return;
        }
        // All at once: the first ones can make a later one a duplicate, but not one without a user.
        let empty: Vec<usize> = (0..self.found.len())
            .filter(|ix| self.is_ticked(*ix))
            .filter(|ix| self.verdicts.get(*ix) == Some(&Verdict::NeedsUser))
            .collect();
        for row in empty.into_iter().filter_map(|ix| self.rows.get(ix)) {
            row.user
                .update(cx, |i, cx| i.set_value(user.clone(), window, cx));
        }
        self.judge(cx);
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.judge(cx);
        let (ticked, without_user) = self.counts();
        if ticked == 0 || without_user > 0 {
            return;
        }
        let left_out = self.left_out();
        let choices = self.choices(cx);
        let in_workspace = self.in_workspace == Some(true);
        let saved = self.manager.update(cx, |m, cx| {
            m.import(&self.found, &choices, in_workspace, cx)
        });
        match saved {
            Err(why) => {
                self.problem = Some(t!("import-connections-failed", why = why));
            }
            Ok(_) if left_out.is_empty() => window.close_dialog(cx),
            Ok(count) => {
                self.problem = None;
                self.report = Some((count, left_out));
            }
        }
        cx.notify();
    }

    /// A line for everything that does not come along. A row the user unticked is not in it.
    fn left_out(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (ix, found) in self.found.iter().enumerate() {
            let name = &found.profile.name;
            if self.is_ticked(ix) {
                let caution = match &found.state {
                    State::Unticked(why) => Some(caution_text(*why)),
                    _ => None,
                };
                let notes = caution.into_iter().chain(found.notes.iter().map(note_text));
                lines.extend(notes.map(|note| format!("{name}: {note}")));
            } else if let Some(why) = self.why_not(ix) {
                let name = t!("import-connections-not-imported", name = name.clone());
                lines.push(format!("{name}: {why}"));
            }
        }
        lines
    }

    /// Why the row is not imported, unless it is only the user who does not want it.
    fn why_not(&self, ix: usize) -> Option<String> {
        let found = self.found.get(ix)?;
        match (&found.state, self.verdicts.get(ix)?) {
            (State::Refused(why), _) => Some(refusal_text(why)),
            (_, Verdict::Have(name)) => Some(t!("import-connections-have", name = name.clone())),
            (_, Verdict::SameAs(first)) => {
                let name = self.found.get(*first)?.profile.name.clone();
                Some(t!("import-connections-same", name = name))
            }
            (_, Verdict::NotShareable(_)) => Some(t!("import-connections-not-shareable")),
            (State::Unticked(why), _) => Some(caution_text(*why)),
            _ => None,
        }
    }

    // ---- drawing -------------------------------------------------------------------------------

    fn notes(&self, ix: usize) -> Vec<String> {
        let Some(found) = self.found.get(ix) else {
            return Vec::new();
        };
        let tag = match found.profile.color {
            EnvTag::Prod => Some(t!("import-connections-production")),
            EnvTag::Staging => Some(t!("import-connections-staging")),
            _ => None,
        };
        let caution = match &found.state {
            State::Unticked(why) => Some(caution_text(*why)),
            _ => None,
        };
        // Once, when it is both.
        let why = self.why_not(ix).filter(|why| Some(why) != caution.as_ref());
        why.into_iter()
            .chain(caution)
            .chain(tag)
            .chain(found.notes.iter().map(note_text))
            .collect()
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (found, row) = (self.found.get(ix)?, self.rows.get(ix)?);
        let muted = cx.theme().muted_foreground;
        let can_tick = self.can_tick(ix);
        let notes = self.notes(ix);
        let name = found.profile.name.clone();
        // The notes are read out with the row they belong to.
        let said = [name.clone(), found.address.clone()]
            .into_iter()
            .chain(notes.iter().cloned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let cell = |id: &'static str, text: String, width: f32| {
            let label = Label::new(text.clone()).id((id, ix)).truncate();
            div()
                .id((id, ix + self.found.len()))
                .w(px(width))
                .flex_shrink_0()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                })
                .child(if can_tick {
                    label
                } else {
                    label.text_color(muted)
                })
        };
        let user: AnyElement =
            if found.profile.is_networked() && !matches!(found.state, State::Refused(_)) {
                Input::new(&row.user)
                    .id(("import-connections-user", ix))
                    .aria_label(t!("import-connections-user-of", name = name.clone()))
                    .small()
                    .into_any_element()
            } else {
                Label::new("–")
                    .id(("import-connections-no-user", ix))
                    .text_color(muted)
                    .into_any_element()
            };
        Some(
            h_flex()
                .items_start()
                .gap(ui::space::SM)
                .py(ui::space::XS)
                .child(
                    div().w(px(TICK_WIDTH)).flex_shrink_0().child(
                        Checkbox::new(("import-connections-tick", ix))
                            .accessibility_label(said)
                            .checked(self.is_ticked(ix))
                            .disabled(!can_tick)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if let Some(row) = this.rows.get_mut(ix) {
                                    row.ticked = *on;
                                }
                                this.judge(cx);
                            })),
                    ),
                )
                .child(cell("import-connections-name", name, NAME_WIDTH))
                .child(cell(
                    "import-connections-address",
                    found.address.clone(),
                    ADDRESS_WIDTH,
                ))
                .child(div().w(px(USER_WIDTH)).flex_shrink_0().child(user))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .children(notes.into_iter().enumerate().map(|(n, note)| {
                            Label::new(note)
                                .id(SharedString::from(format!(
                                    "import-connections-note-{ix}-{n}"
                                )))
                                .text_size(ui::text::SM)
                                .text_color(muted)
                        })),
                )
                .into_any_element(),
        )
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let column = |text: SharedString, width: f32| {
            div().w(px(width)).flex_shrink_0().child(
                ui::named_label(text)
                    .text_size(ui::text::SM)
                    .text_color(muted),
            )
        };
        h_flex()
            .gap(ui::space::SM)
            .pb(ui::space::XS)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().w(px(TICK_WIDTH)).flex_shrink_0())
            .child(column(t!("import-connections-name").into(), NAME_WIDTH))
            .child(column(
                t!("import-connections-goes-to").into(),
                ADDRESS_WIDTH,
            ))
            .child(column(t!("import-connections-user").into(), USER_WIDTH))
            .child(ui::caption(t!("import-connections-notes"), cx))
    }

    fn save_in(&self, chosen: bool, cx: &mut Context<Self>) -> Div {
        let places = [
            (false, t!("connections-form-save-in-computer")),
            (true, t!("connections-form-save-in-workspace")),
        ];
        h_flex()
            .gap(ui::space::SM)
            .child(ui::caption(t!("connections-form-save-in"), cx))
            .children(places.map(|(shared, label)| {
                Button::new(("import-connections-save-in", usize::from(shared)))
                    .small()
                    .outline()
                    .selected(chosen == shared)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.in_workspace = Some(shared);
                        this.judge(cx);
                    }))
            }))
    }

    /// One user for all, while any row came without one. It stays when all have theirs, so that
    /// the keyboard is not left without a place.
    fn user_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let unknown = |f: &Found| {
            f.profile.is_networked()
                && f.profile.user.is_empty()
                && !matches!(f.state, State::Refused(_))
        };
        if !self.found.iter().any(unknown) {
            return None;
        }
        let (_, without) = self.counts();
        let off = without == 0 || self.user_for_all.read(cx).value().trim().is_empty();
        Some(
            h_flex()
                .gap(ui::space::SM)
                .child(Label::new(t!("import-connections-one-user")).id("import-connections-one"))
                .child(
                    div().w(px(USER_WIDTH)).child(
                        Input::new(&self.user_for_all)
                            .id("import-connections-user-for-all")
                            .aria_label(t!("import-connections-one-user"))
                            .small(),
                    ),
                )
                .child(
                    Button::new("import-connections-use-for-all")
                        .small()
                        .label(t!("import-connections-use-for-all"))
                        .disabled(off)
                        .on_click(cx.listener(|this, _, w, cx| this.use_for_all(w, cx))),
                ),
        )
    }

    fn preview(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let danger = cx.theme().danger;
        let from = h_flex()
            .gap(ui::space::SM)
            .children(self.place.as_ref().map(|place| {
                div().w(px(380.)).child(
                    Select::new(&place.state)
                        .accessibility_label(t!("import-connections-from"))
                        .small(),
                )
            }))
            .child(
                Button::new("import-connections-file")
                    .small()
                    .outline()
                    .label(t!("import-connections-choose-file"))
                    .on_click(cx.listener(|this, _, w, cx| this.choose_file(w, cx))),
            );
        let list: Option<AnyElement> = if self.looking.is_some() && self.found.is_empty() {
            Some(ui::loading_inline(t!("import-connections-looking"), cx).into_any_element())
        } else if self.places.is_empty() {
            Some(
                Label::new(t!("import-connections-nothing-found"))
                    .id("import-connections-nothing-found")
                    .into_any_element(),
            )
        } else if self.found.is_empty() {
            None
        } else {
            let rows: Vec<AnyElement> = (0..self.found.len())
                .filter_map(|ix| self.row(ix, cx))
                .collect();
            Some(
                v_flex()
                    .child(self.header(cx))
                    .child(
                        v_flex()
                            .id("import-connections-list")
                            .max_h(list_height(window))
                            .overflow_y_scroll()
                            .children(rows),
                    )
                    .into_any_element(),
            )
        };
        v_flex()
            .gap(ui::space::MD)
            .child(from)
            .children(self.in_workspace.map(|shared| self.save_in(shared, cx)))
            .children(self.problem.clone().map(|why| {
                Label::new(why)
                    .id("import-connections-problem")
                    .text_color(danger)
            }))
            .children(list)
            .children(self.user_bar(cx))
            .child(ui::caption(t!("import-connections-passwords"), cx))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let bar = h_flex()
            // Enter presses the button that has the focus.
            .key_context(CTX_SETTINGS)
            .w_full()
            .gap(ui::space::SM);
        if let Some((_, left_out)) = &self.report {
            let text = left_out.join("\n");
            return bar
                .child(ui::spacer())
                .child(
                    Button::new("import-connections-copy")
                        .small()
                        .label(t!("import-connections-copy"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        }),
                )
                .child(
                    Button::new("import-connections-close")
                        .small()
                        .primary()
                        .label(t!("import-connections-close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                );
        }
        let (ticked, without_user) = self.counts();
        let why_off = match (self.found.is_empty(), ticked, without_user) {
            (true, ..) => None,
            (_, 0, _) => Some(t!("import-connections-none-ticked")),
            (_, _, 0) => None,
            (_, _, n) => Some(t!("import-connections-need-user", n = n)),
        };
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .children(why_off.map(|why| ui::caption(why, cx))),
        )
        .child(
            Button::new("import-connections-cancel")
                .debug_selector(|| "import-connections-cancel".into())
                .small()
                .label(t!("connections-cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
            Button::new("import-connections-go")
                .debug_selector(|| "import-connections-go".into())
                .small()
                .primary()
                .label(t!("import-connections-go", n = ticked))
                // While a file is read, the list is still that of the one before.
                .disabled(ticked == 0 || without_user > 0 || self.reading.is_some())
                .on_click(cx.listener(|this, _, w, cx| this.import(w, cx))),
        )
    }
}

impl Render for ImportConnectionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match &self.report {
            None => self.preview(window, cx),
            Some((count, left_out)) => v_flex()
                .gap(ui::space::MD)
                .child(Label::new(t!("import-connections-done", n = *count)).id("done"))
                .child(ui::caption(t!("import-connections-left-out"), cx))
                .child(
                    v_flex()
                        .id("import-connections-report")
                        .max_h(list_height(window))
                        .overflow_y_scroll()
                        .gap(ui::space::XS)
                        .children(left_out.iter().enumerate().map(|(n, line)| {
                            Label::new(line.clone()).id(("import-connections-line", n))
                        })),
                ),
        };
        page.key_context(CTX_SETTINGS)
    }
}

/// The list gives way in a small window, so that the buttons stay in it.
fn list_height(window: &Window) -> Pixels {
    (window.viewport_size().height - px(AROUND_LIST)).clamp(px(MIN_LIST_HEIGHT), px(LIST_HEIGHT))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn tool_name(tool: Tool) -> &'static str {
    match tool {
        Tool::DBeaver => "DBeaver",
        Tool::DataGrip => "DataGrip",
        Tool::BeekeeperStudio => "Beekeeper Studio",
    }
}

fn unread(e: &ForeignError) -> String {
    match e {
        ForeignError::Credentials => t!("import-connections-credentials"),
        ForeignError::Encrypted => t!("import-connections-encrypted"),
        ForeignError::NotRecognised => t!("import-connections-not-recognised"),
        ForeignError::Damaged => t!("import-connections-damaged"),
        ForeignError::TooLarge => t!("import-connections-too-large"),
        ForeignError::Io(e) => t!("import-connections-unreadable", why = e.to_string()),
    }
}

fn caution_text(why: Caution) -> String {
    match why {
        Caution::SshTunnel => t!("import-connections-ssh"),
        Caution::OtherTunnel => t!("import-connections-tunnel"),
        Caution::SettingsUnknown => t!("import-connections-settings-unknown"),
    }
}

fn note_text(note: &Note) -> String {
    match note {
        Note::ProxyUser => t!("import-connections-note-proxy-user"),
        Note::TlsVerifiesHostToo => t!("import-connections-note-tls-host"),
        Note::CertificatesNotFiles => t!("import-connections-note-key-store"),
        Note::ClientKeyFormat => t!("import-connections-note-key-format"),
        Note::CertificateWithoutKey => t!("import-connections-note-half-certificate"),
        Note::SignInMethod => t!("import-connections-note-sign-in"),
        Note::StartupSql => t!("import-connections-note-startup"),
        Note::ShellCommands => t!("import-connections-note-commands"),
        Note::FolderShortened => t!("import-connections-note-folder"),
        Note::OtherParameters => t!("import-connections-note-other-parameters"),
        Note::Parameters(names) => {
            t!(
                "import-connections-note-parameters",
                names = names.join(", ")
            )
        }
    }
}

fn refusal_text(why: &Refusal) -> String {
    match why {
        Refusal::Engine(name) if name.is_empty() => t!("import-connections-no-engine"),
        Refusal::Engine(name) => t!("import-connections-engine", name = name.clone()),
        Refusal::NoAddress => t!("import-connections-no-address"),
        Refusal::BadPort => t!("import-connections-bad-port"),
        Refusal::SeveralHosts => t!("import-connections-several-hosts"),
        Refusal::Variable => t!("import-connections-variable"),
        Refusal::SocketFile => t!("import-connections-socket"),
        Refusal::UnknownTlsMode => t!("import-connections-tls-mode"),
        Refusal::MissingProfile => t!("import-connections-missing-profile"),
        Refusal::CloudWorkspace => t!("import-connections-cloud"),
        Refusal::MissingFile(path) => {
            t!(
                "import-connections-missing-file",
                path = path.display().to_string()
            )
        }
    }
}

/// Open the dialog, which then looks for the files below `roots`.
pub fn open(
    manager: Entity<ConnectionManager>,
    roots: Option<ForeignRoots>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ImportConnectionsDialog> {
    let view = cx.new(|cx| ImportConnectionsDialog::new(manager, roots, window, cx));
    let shown = view.downgrade();
    let content = view.clone();
    window.open_dialog(cx, move |d, _, cx| {
        let footer = shown.upgrade().map(|d| d.update(cx, |d, cx| d.footer(cx)));
        d.title(t!("import-connections-title"))
            .width(px(WIDTH))
            // Only its buttons act: Enter elsewhere must not import.
            .on_ok(|_, _, _| false)
            .child(content.clone())
            .children(footer.map(|f| f.pt(ui::space::MD)))
    });
    view
}
