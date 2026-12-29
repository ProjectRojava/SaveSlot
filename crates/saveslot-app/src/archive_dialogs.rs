//! Export and import of the settings (ADR-105): one dialog that writes the file, and one that shows
//! what a file would change and imports what is ticked. `saveslot_store` compares and writes.

mod export;
mod import;

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, WindowExt as _, h_flex};
use gpui_kit::{
    App, Div, Entity, ParentElement as _, PathPromptOptions, Pixels, SharedString, Styled as _,
    Window, px,
};
use saveslot_core::archive::Section;
use saveslot_core::keymap::Os;
use saveslot_lang::{FormatStyle, InspectionProfile, Layer as _, TemplateSet};
use saveslot_store::{Setup, Store};
use saveslot_transfer::template::Template;

use crate::connection_manager::ConnectionManager;
use crate::extractors::Extractors;
use crate::i18n::t;
use crate::keymap::{self, CATALOGUE};
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::{settings_view, theme, theme_watch, ui};

pub(crate) use export::ExportDialog;
pub(crate) use import::ImportDialog;

const WIDTH: f32 = 760.;
/// What a dialog needs above and below the part that scrolls.
const AROUND: f32 = 290.;

/// The part that scrolls gives way in a small window, so that the buttons stay in it.
fn scroll_height(window: &Window) -> Pixels {
    (window.viewport_size().height - px(AROUND)).clamp(px(90.), px(640.))
}

fn read_setup(store: &Store) -> Setup {
    store.read_setup(Os::current(), &CATALOGUE)
}

fn section_name(section: Section) -> String {
    t!(match section {
        Section::Settings => "archive-settings",
        Section::Keymap => "archive-keymap",
        Section::CodeStyle => "archive-code-style",
        Section::Inspections => "archive-inspections",
        Section::Templates => "archive-templates",
        Section::Extractors => "archive-extractors",
        Section::Themes => "archive-themes",
        Section::Tools => "archive-tools",
        Section::DataSources => "archive-data-sources",
    })
}

/// One text, which a screen reader reads too, in small letters.
fn line(id: String, text: String) -> Label {
    Label::new(text)
        .text_size(ui::text::SM)
        .id(SharedString::from(id))
}

fn section_icon(section: Section) -> IconName {
    match section {
        Section::Settings => IconName::Settings,
        Section::Keymap => IconName::Keyboard,
        Section::CodeStyle => IconName::CaseSensitive,
        Section::Inspections => IconName::ShieldCheck,
        Section::Templates => IconName::Braces,
        Section::Extractors => IconName::FileSpreadsheet,
        Section::Themes => IconName::Palette,
        Section::Tools => IconName::Wrench,
        Section::DataSources => IconName::Database,
    }
}

/// The icon of a part, as large in every list of parts.
fn section_mark(section: Section, cx: &App) -> Icon {
    Icon::new(section_icon(section))
        .size_4()
        .flex_shrink_0()
        .text_color(cx.theme().muted_foreground)
}

/// A reason as a sentence of its own: the crates below word it to stand after a name.
fn sentence(why: &str) -> String {
    let mut letters = why.chars();
    let first = letters.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(letters).collect()
}

/// A promise about the file or the import, with an icon.
fn assurance(icon: IconName, text: String, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .gap(ui::space::SM)
        .child(Icon::new(icon).size_3p5().text_color(muted))
        .child(ui::caption(text, cx))
}

/// Whole sentences about what does not come along, under one heading.
fn left_out_lines(why: &[String], cx: &App) -> Option<Div> {
    let lines = why.iter().enumerate();
    let lines = lines.map(|(n, why)| line(format!("archive-note-{n}"), why.clone()));
    (!why.is_empty()).then(|| {
        ui::panel(cx)
            .flex_shrink_0()
            .child(ui::panel_head(cx).child(ui::named_label(t!("archive-does-not-come-along"))))
            .children(ui::rows(lines, cx))
    })
}

/// Whether a text can be used where it is kept.
fn judge(section: Section, text: &str) -> Result<(), String> {
    match section {
        Section::CodeStyle => FormatStyle::from_toml(text)
            .map(|_| ())
            .map_err(|e| e.to_string()),
        Section::Inspections => InspectionProfile::parse(text).map(|_| ()),
        Section::Templates => TemplateSet::parse(text).map(|_| ()),
        Section::Extractors => Template::compile("", text)
            .map(|_| ())
            .map_err(|e| e.to_string()),
        Section::Themes => theme::check_file(text),
        // These are read by the crate that compares them.
        Section::Settings | Section::Keymap | Section::Tools | Section::DataSources => Ok(()),
    }
}

/// Whether something is open that a dialog must not cover, or that an import would be lost to. If
/// so, the user is told.
fn is_in_the_way(manager: &Entity<ConnectionManager>, window: &mut Window, cx: &mut App) -> bool {
    let why = if manager.read(cx).is_editing() {
        t!("archive-close-connection")
    } else if window.has_active_dialog(cx) {
        t!("archive-close-dialog")
    } else {
        return false;
    };
    notify(window, cx, Notice::new(Severity::Warning, why, ""));
    true
}

pub(crate) fn start_export(
    manager: &Entity<ConnectionManager>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<ExportDialog>> {
    (!is_in_the_way(manager, window, cx)).then(|| export::open(window, cx))
}

/// Asks for the file, then shows what is in it.
pub(crate) fn start_import(manager: &Entity<ConnectionManager>, window: &mut Window, cx: &mut App) {
    if is_in_the_way(manager, window, cx) {
        return;
    }
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    let manager = manager.clone();
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(mut paths))) = picked.await
                && let Some(path) = paths.pop()
            {
                cx.update(|window, cx| open_import(&manager, &path, window, cx))
                    .ok();
            }
        })
        .detach();
}

pub(crate) fn open_import(
    manager: &Entity<ConnectionManager>,
    path: &Path,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<ImportDialog>> {
    // The window can be used while the file is chosen.
    (!is_in_the_way(manager, window, cx))
        .then(|| import::open(manager.clone(), path.to_path_buf(), window, cx))
}

/// Everything of the config folder was changed: read it again and apply it as at the start.
fn setup_changed(manager: &Entity<ConnectionManager>, window: &mut Window, cx: &mut App) {
    let store = cx.global::<AppState>().store.clone();
    // The themes first: the settings may choose a new one.
    theme_watch::take(store.read_theme_files(), true, window, cx);
    theme_watch::ensure(window, cx);
    let settings = store.load_settings().settings;
    let user = &mut cx.global_mut::<AppState>().settings.user;
    let before = std::mem::replace(user, settings.clone()).general.theme;
    settings_view::apply(&settings, before, window, cx);
    let shortcuts = store.load_keymap(Os::current(), &CATALOGUE).file;
    keymap::install(&shortcuts, cx);
    Extractors::reload(cx);
    manager.update(cx, |m, cx| m.reload_own(cx));
}
