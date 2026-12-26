//! Theme files that apply when they are saved (ADR-103): watches the themes folder, hands what is
//! in it to the catalogue, and says what is wrong with a file or a chosen theme, once.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui_kit::{App, AppContext as _, Global, Window};
use saveslot_store::{Store, Watcher};

use crate::i18n::t;
use crate::notify::{self, Notice, Severity, notify};
use crate::state::AppState;
use crate::theme::{self, ReadFiles, ThemeCatalog};

const EVERY: Duration = Duration::from_millis(500);

/// A global, because Settings can start the watching as well as the main window.
#[derive(Default)]
struct ThemeWatch {
    running: bool,
    /// Title and text of what the user was told and is still so.
    told: Vec<(String, String)>,
}

impl Global for ThemeWatch {}

/// Watch the themes folder, if it is there and is not watched yet.
pub(crate) fn ensure(window: &mut Window, cx: &mut App) {
    let watch = cx.default_global::<ThemeWatch>();
    if watch.running {
        return;
    }
    watch.running = true;
    let store = cx.global::<AppState>().store.clone();
    window
        .spawn(cx, async move |cx| {
            let mut watched: Option<Watched> = None;
            loop {
                let (here, before) = (store.clone(), watched.take());
                let (now, read) = cx
                    .background_spawn(async move { look(&here, before) })
                    .await;
                watched = now;
                let more = cx.update(|window, cx| {
                    take(read, false, window, cx);
                    let more = watched.is_some() || in_doubt(cx);
                    cx.default_global::<ThemeWatch>().running = more;
                    more
                });
                if !more.unwrap_or(false) {
                    return;
                }
                loop {
                    cx.background_executor().timer(EVERY).await;
                    let Ok(doubt) = cx.update(|_, cx| in_doubt(cx)) else {
                        return;
                    };
                    let Some(w) = &watched else { break };
                    if doubt || !w.watcher.drain().is_empty() {
                        break;
                    }
                    let here = store.clone();
                    let now = cx.background_spawn(async move { place(&here) }).await;
                    if now.as_ref() != Some(&w.place) {
                        break;
                    }
                }
            }
        })
        .detach();
}

/// The folder a watcher was started for. Pointing a link elsewhere reports nothing, and where a
/// folder is deleted and made again, a watcher may stay with the old one.
#[derive(Debug, PartialEq)]
struct Place {
    path: PathBuf,
    /// `None` where the file system does not say.
    made: Option<SystemTime>,
}

struct Watched {
    place: Place,
    watcher: Watcher,
}

/// Where the themes folder really is, since a link to a folder of dotfiles reports nothing itself.
fn place(store: &Store) -> Option<Place> {
    let path = store.themes_dir().canonicalize().ok()?;
    let about = path.metadata().ok().filter(|m| m.is_dir())?;
    let made = about.created().ok();
    Some(Place { path, made })
}

/// One look at the folder, and its watcher: none if the folder is not there.
fn look(store: &Store, before: Option<Watched>) -> (Option<Watched>, ReadFiles) {
    // Watch first, so nothing changes unnoticed while the files are read.
    let watched = place(store).map(|place| {
        before
            .filter(|w| w.place == place)
            .unwrap_or_else(|| Watched {
                watcher: Watcher::start(std::slice::from_ref(&place.path)),
                place,
            })
    });
    (watched, store.read_theme_files())
}

fn in_doubt(cx: &App) -> bool {
    cx.try_global::<ThemeCatalog>()
        .is_some_and(|c| c.in_doubt())
}

/// Takes in what is in the themes folder now (see [`theme::take_files`]) and tells the user.
pub(crate) fn take(read: ReadFiles, at_once: bool, window: &mut Window, cx: &mut App) {
    theme::take_files(read, at_once, cx);
    tell(window, cx);
}

/// Shows a notice for each fault that is new and takes away those that are over. One the user has
/// closed does not come back while the fault is the same.
pub(crate) fn tell(window: &mut Window, cx: &mut App) {
    let Some(catalog) = cx.try_global::<ThemeCatalog>() else {
        return;
    };
    let mut now: Vec<(String, String)> = catalog
        .faults()
        .map(|f| {
            let (file, why) = (theme::file_name(&f.path), f.why.as_str());
            let text = if f.kept {
                t!("theme-file-bad-kept", file = file, why = why)
            } else {
                t!("theme-file-bad-gone", file = file, why = why)
            };
            (t!("theme-file-bad").to_string(), text.to_string())
        })
        .collect();
    let dark = theme::is_dark(cx);
    let name = theme::chosen(dark, cx);
    if catalog.missing(&name, dark) {
        let default = catalog.resolve(&name, dark).name.to_string();
        now.push((
            t!("theme-missing").to_string(),
            t!(
                "theme-missing-body",
                mode = if dark { "dark" } else { "light" },
                name = name,
                default = default
            )
            .to_string(),
        ));
    }
    let before = std::mem::replace(&mut cx.default_global::<ThemeWatch>().told, now.clone());
    for (title, text) in before.iter().filter(|n| !now.contains(n)) {
        notify::dismiss(window, cx, title, text);
    }
    for (title, text) in now.into_iter().filter(|n| !before.contains(n)) {
        notify(window, cx, Notice::new(Severity::Warning, title, text));
    }
}

#[cfg(test)]
pub(crate) fn watching_for_test(cx: &mut App) -> bool {
    cx.default_global::<ThemeWatch>().running
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_made_again_is_another_place() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_owned(), dir.path().to_owned());
        assert_eq!(place(&store), None);
        std::fs::create_dir_all(store.themes_dir()).unwrap();
        let before = place(&store);
        assert!(before.is_some());
        std::fs::write(store.themes_dir().join("a.json"), "{}").unwrap();
        assert_eq!(place(&store), before, "a new file in it does not move it");
        std::fs::remove_dir_all(store.themes_dir()).unwrap();
        // The clocks of file systems are coarse.
        std::thread::sleep(Duration::from_millis(50));
        std::fs::create_dir_all(store.themes_dir()).unwrap();
        assert_ne!(place(&store), before);
    }
}
