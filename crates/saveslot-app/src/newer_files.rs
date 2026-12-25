//! The only window SaveSlot shows when a newer version saved its files (ADR-096).
//!
//! It runs instead of the app, before settings, the local database or the log are opened, so there
//! is no `AppState` here and nothing below may ask for one.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Root, TitleBar, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, Menu, MenuItem,
    ParentElement as _, Render, SharedString, Styled as _, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use saveslot_store::{APP_NAME, NewerFile};

use crate::actions::Quit;
use crate::i18n::t;
use crate::{assets, keymap, theme, ui};

/// Show the window; returns when the app quits.
pub(crate) fn run(files: Vec<NewerFile>) {
    // Also for someone who started it from a terminal, or has no display.
    eprintln!("{}\n{}", title(), t!("newer-files-body"));
    for (name, needs) in lines(&files) {
        eprintln!("  {name}: {needs}");
    }
    eprintln!("{}", what_to_do(&files));

    let app = gpui_kit::application().with_assets(assets::Assets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::install_icon_resolver(cx);
        ui::load_fonts(cx);
        keymap::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![Menu {
            name: APP_NAME.into(),
            items: vec![MenuItem::action(t!("newer-files-quit"), Quit)],
            disabled: false,
        }]);
        let height = 250. + 24. * files.len() as f32;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(560.), px(height)), cx)),
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..TitleBar::title_bar_options()
            }),
            // As in `main`: Linux finds the icon by this name.
            app_id: Some("saveslot".into()),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            // The user's theme is in a file that may be one of these: follow the system.
            theme::init_theme(window, None, cx);
            let view = cx.new(|cx| NewerFilesView::new(files, window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .expect("failed to open window");
        cx.activate(true);
    });
}

fn title() -> String {
    t!("newer-files-title", version = env!("CARGO_PKG_VERSION"))
}

/// Each file's name and what it needs.
fn lines(files: &[NewerFile]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|f| {
            let needs = match &f.needs {
                Some(release) => t!("newer-files-needs", needs = release.as_str()),
                None => t!("newer-files-needs-unknown"),
            };
            (f.name.to_owned(), needs)
        })
        .collect()
}

/// "That version" only makes sense when the list names a single one.
fn what_to_do(files: &[NewerFile]) -> String {
    let one = files
        .first()
        .is_some_and(|a| a.needs.is_some() && files.iter().all(|b| b.needs == a.needs));
    if one {
        t!("newer-files-install-that")
    } else {
        t!("newer-files-install-newest")
    }
}

struct NewerFilesView {
    files: Vec<NewerFile>,
    /// The test platform ignores `quit`.
    #[cfg(test)]
    quit_requested: bool,
}

impl NewerFilesView {
    fn new(files: Vec<NewerFile>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // On macOS an app outlives its last window, and this one would have no way back.
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = me.update(cx, |v, cx| v.quit(cx));
            true
        });
        Self {
            files,
            #[cfg(test)]
            quit_requested: false,
        }
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.quit_requested = true;
        }
        cx.quit();
    }
}

impl Render for NewerFilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut list = v_flex().gap_1();
        for (name, needs) in lines(&self.files) {
            list = list.child(
                h_flex()
                    // A label is told apart by its line of code, so in a loop a screen reader
                    // would get only the first row.
                    .id(SharedString::from(name.clone()))
                    .gap_4()
                    .child(div().w(px(150.)).child(Label::new(name)))
                    .child(Label::new(needs).text_color(muted)),
            );
        }
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new())
            .child(
                v_flex()
                    .flex_1()
                    .gap_4()
                    .p(ui::space::XL)
                    .child(ui::heading_font(div(), cx).text_lg().child(title()))
                    .child(Label::new(t!("newer-files-body")))
                    .child(list)
                    .child(Label::new(what_to_do(&self.files)))
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("newer-files-open-folder")
                                    .label(t!("newer-files-open-folder"))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        if let Some(file) = v.files.first() {
                                            cx.reveal_path(&file.path);
                                        }
                                    })),
                            )
                            .child(
                                div().debug_selector(|| "newer-files-quit".into()).child(
                                    Button::new("newer-files-quit")
                                        .primary()
                                        .label(t!("newer-files-quit"))
                                        .on_click(cx.listener(|v, _, _, cx| v.quit(cx))),
                                ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::component::Root;
    use gpui_kit::{Entity, TestAppContext, VisualTestContext};
    use saveslot_store::NewerFile;

    use super::*;

    fn file(name: &'static str, needs: Option<&str>) -> NewerFile {
        NewerFile {
            name,
            path: PathBuf::from("/cfg").join(name),
            needs: needs.map(str::to_owned),
        }
    }

    #[test]
    fn lines_name_each_file_and_what_it_needs() {
        let files = [
            file("settings.toml", Some("0.11.0")),
            file("saveslot.db", None),
        ];
        assert_eq!(
            lines(&files),
            [
                (
                    "settings.toml".to_owned(),
                    "needs SaveSlot 0.11.0 or newer".to_owned()
                ),
                (
                    "saveslot.db".to_owned(),
                    "needs a newer SaveSlot".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn that_version_is_named_only_when_every_file_needs_the_same_one() {
        let that = "Install that version to carry on.";
        let newest = "Install the newest SaveSlot to carry on.";
        for (needs, hint) in [
            (vec![Some("0.11.0")], that),
            (vec![Some("0.11.0"), Some("0.11.0")], that),
            (vec![Some("0.11.0"), Some("0.12.0")], newest),
            (vec![Some("0.11.0"), None], newest),
            (vec![None], newest),
        ] {
            let files: Vec<_> = needs.iter().map(|n| file("settings.toml", *n)).collect();
            assert_eq!(what_to_do(&files), hint, "{needs:?}");
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<NewerFilesView>, VisualTestContext) {
        cx.update(gpui_kit::init);
        let mut view = None;
        let window = cx.add_window(|window, cx| {
            let v = cx.new(|cx| {
                NewerFilesView::new(vec![file("settings.toml", Some("0.11.0"))], window, cx)
            });
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        cx.run_until_parked();
        let visual = VisualTestContext::from_window(window.into(), cx);
        (view.expect("the window was built"), visual)
    }

    #[gpui_kit::test]
    fn the_quit_button_ends_the_app(cx: &mut TestAppContext) {
        let (view, mut cx) = open(cx);
        let button = cx.debug_bounds("newer-files-quit").expect("it is shown");
        assert!(!view.read_with(&cx, |v, _| v.quit_requested));
        cx.simulate_click(button.center(), gpui_kit::Modifiers::default());
        assert!(view.read_with(&cx, |v, _| v.quit_requested));
    }

    #[gpui_kit::test]
    fn closing_the_window_ends_the_app(cx: &mut TestAppContext) {
        let (view, mut cx) = open(cx);
        assert!(cx.simulate_close());
        assert!(view.read_with(&cx, |v, _| v.quit_requested));
    }
}
