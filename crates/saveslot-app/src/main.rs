//! SaveSlot desktop application entry point (ADR-001: binary `saveslot`).
// A panic on a path the user can reach is a bug: handle the error or state the invariant with `expect`.
#![warn(clippy::unwrap_used)]
// Release builds are desktop apps on Windows: no console window opens with them (and closing one
// cannot take the app down). Debug builds keep the console for log output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod admin_tab;
#[cfg(test)]
mod admin_ui_tests;
mod anim;
mod app_view;
mod archive_dialogs;
#[cfg(test)]
mod archive_ui_tests;
mod assets;
#[cfg(test)]
mod auth_ui_tests;
mod bookmarks_panel;
#[cfg(test)]
mod bookmarks_ui_tests;
#[cfg(test)]
mod bulk_ui_tests;
mod chart;
#[cfg(test)]
mod chart_ui_tests;
mod cockroach_job_dialog;
#[cfg(test)]
mod cockroach_job_ui_tests;
#[cfg(test)]
mod columns_ui_tests;
mod comment_dialog;
#[cfg(test)]
mod compare_ui_tests;
mod connect;
mod connection_form;
mod connection_manager;
mod copy_dialog;
#[cfg(test)]
mod copy_ui_tests;
#[cfg(test)]
mod data_search_ui_tests;
mod data_search_view;
mod data_tab;
#[cfg(test)]
mod data_ui_tests;
#[cfg(test)]
mod ddl_folder_ui_tests;
mod ddl_problems_tab;
mod deps_tab;
mod diagram_tab;
#[cfg(test)]
mod diagram_ui_tests;
mod diff_view;
mod drop_dialog;
#[cfg(test)]
mod drop_ui_tests;
mod dump_dialog;
#[cfg(test)]
mod dump_ui_tests;
#[cfg(test)]
mod edit_ui_tests;
#[cfg(test)]
mod editing_ui_tests;
mod engine_icon;
#[cfg(test)]
mod explorer_ui_tests;
mod export;
mod export_dialog;
#[cfg(test)]
mod export_ui_tests;
#[cfg(test)]
#[cfg(unix)]
mod external_tool_ui_tests;
mod extractors;
mod files_panel;
#[cfg(test)]
mod files_ui_tests;
#[cfg(test)]
mod filter_bar_ui_tests;
mod form_model;
mod generate_tab;
#[cfg(test)]
mod generate_ui_tests;
mod geo;
#[cfg(test)]
mod geo_ui_tests;
#[cfg(test)]
mod git_ui_tests;
mod grants_dialog;
#[cfg(test)]
mod grants_ui_tests;
mod grid;
mod guard_dialog;
#[cfg(test)]
mod guard_ui_tests;
mod help;
#[cfg(test)]
mod history_ui_tests;
mod history_view;
mod i18n;
mod import;
mod import_connections_dialog;
#[cfg(test)]
mod import_connections_ui_tests;
mod import_dialog;
#[cfg(test)]
mod import_ui_tests;
mod info_tab;
mod inspector;
mod jobs_tab;
#[cfg(test)]
mod kept_files_tests;
mod keymap;
mod keymap_page;
#[cfg(test)]
mod keymap_ui_tests;
#[cfg(test)]
mod language_ui_tests;
mod logging;
mod main_window;
mod maintenance_dialog;
#[cfg(test)]
mod maintenance_ui_tests;
mod mapping_dialog;
#[cfg(test)]
mod mapping_ui_tests;
#[cfg(test)]
mod measure_tests;
#[cfg(test)]
mod navigation_ui_tests;
mod newer_files;
mod notify;
mod object_dialog;
#[cfg(test)]
mod object_dialog_ui_tests;
mod op_log;
#[cfg(test)]
mod output_ui_tests;
mod palette;
mod param_dialog;
#[cfg(test)]
mod param_ui_tests;
mod perf;
#[cfg(test)]
mod plan_ui_tests;
mod profile_connections;
mod query_tab;
#[cfg(test)]
mod query_ui_tests;
mod record_dialog;
#[cfg(test)]
mod record_ui_tests;
mod recording_tab;
mod rename_dialog;
mod resources;
#[cfg(test)]
mod restore_ui_tests;
#[cfg(test)]
mod result_edit_ui_tests;
mod review;
mod routine_tab;
#[cfg(test)]
mod routine_ui_tests;
mod run_config_dialog;
#[cfg(test)]
mod run_config_ui_tests;
mod run_configs;
mod schema_compare_tab;
#[cfg(test)]
mod schema_compare_ui_tests;
mod schema_run_ui;
mod script_dialog;
#[cfg(test)]
mod script_ui_tests;
mod services;
#[cfg(test)]
mod settings_ui_tests;
mod settings_view;
mod sidebar;
#[cfg(test)]
mod soak_tests;
mod source_tab;
#[cfg(test)]
mod sql_colors_ui_tests;
mod state;
mod structure;
#[cfg(test)]
mod structure_ui_tests;
mod table_dialog;
#[cfg(test)]
mod table_dialog_ui_tests;
#[cfg(test)]
mod table_edit_ui_tests;
mod tabs;
mod task_list;
mod task_manager;
mod template_tab;
mod test_data_dialog;
#[cfg(test)]
mod test_data_ui_tests;
mod theme;
#[cfg(test)]
mod theme_ui_tests;
mod theme_watch;
mod tools_page;
#[cfg(test)]
mod tools_page_ui_tests;
#[cfg(test)]
mod tx_ui_tests;
mod ui;
#[cfg(test)]
mod ui_tests;
mod usages_dialog;
#[cfg(test)]
mod usages_ui_tests;
mod value_editor;
#[cfg(test)]
mod value_editor_ui_tests;
mod virtual_dialog;
#[cfg(test)]
mod virtual_ui_tests;
#[cfg(test)]
mod workspace_rename_ui_tests;
mod workspace_state;
#[cfg(test)]
mod workspace_two_machines_ui_tests;
#[cfg(test)]
mod workspace_ui_tests;

use std::sync::Arc;

use gpui_kit::component::{Root, TitleBar};
use gpui_kit::{
    AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use saveslot_pg::DriverRuntime;
use saveslot_store::{APP_NAME, Store};

use crate::app_view::AppView;
use crate::notify::{Notice, Severity, notify};
use crate::state::{AppState, Settings};

fn main() {
    let started = std::time::Instant::now();
    let verbose = std::env::args().any(|a| a == "--verbose" || a == "-v");
    if std::env::args().any(|a| a == "--perf") {
        perf::enable();
    }
    let store = Store::from_env().unwrap_or_else(|| {
        let tmp = std::env::temp_dir().join("saveslot");
        Store::new(tmp.join("config"), tmp.join("data"))
    });
    // Before anything is read or written, the log included: these files are not ours to touch.
    let newer = store.newer_files();
    if !newer.is_empty() {
        return newer_files::run(newer);
    }
    // Settings first: a missing settings.toml is told apart from an upgrade by whether
    // saveslot.db already exists, and `open_db` creates it.
    let loaded_settings = store.load_settings();
    let (db, db_notice) = store.open_db();
    let user_settings = loaded_settings.settings.clone();
    let _log_guard =
        logging::init_logging(&store.log_dir(), verbose, &user_settings.advanced.log_level);
    logging::install_panic_hook(store.crash_dir());
    if std::env::args().any(|a| a == "--force-panic") {
        panic!("forced panic (--force-panic, Phase 0 crash-handler check)");
    }
    tracing::info!(version = %help::version_line(), platform = %help::platform_line(), "starting {APP_NAME}");

    let runtime = Arc::new(DriverRuntime::with_defaults().expect("failed to start driver runtime"));
    let (secrets, keychain_persistent) =
        saveslot_store::open_secret_store(saveslot_store::KEYCHAIN_SERVICE);
    let history = Arc::new(store.history(db.clone(), user_settings.history.max_entries));
    if user_settings.history.max_age_days > 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Err(e) = history.prune_older_than(user_settings.history.max_age_days, now) {
            tracing::warn!(error = %e, "could not prune old history");
        }
    }
    let pending_crashes = store.pending_crashes();
    let saved = store.load_state();
    // Filter history moved from the state file to `saveslot.db` in 0.5; bring the old lists over.
    if let Err(e) = saveslot_store::FilterHistory::new(db.clone()).import(&saved.recent_filters) {
        tracing::warn!(error = %e, "could not import the filter history");
    }
    let window_state = saved.window.unwrap_or_default();

    let app = gpui_kit::application().with_assets(assets::Assets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::install_icon_resolver(cx);
        ui::load_fonts(cx);
        cx.set_reduce_motion(user_settings.general.reduce_motion);
        cx.set_global(AppState {
            store: store.clone(),
            settings: Settings {
                state: saved,
                user: user_settings.clone(),
            },
            runtime: runtime.clone(),
            secrets: Arc::from(secrets),
            keychain_persistent,
            session_secrets: Arc::new(saveslot_store::MemorySecretStore::new()),
            db: db.clone(),
            history: history.clone(),
            workspace: None,
        });
        op_log::install(&runtime, cx);
        let keymap_notices = keymap::start(&store, &user_settings.keybindings, cx);
        cx.set_menus(menus(true));

        let bounds = Bounds::new(
            point(px(window_state.x), px(window_state.y)),
            size(px(window_state.width), px(window_state.height)),
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..TitleBar::title_bar_options()
            }),
            // Linux matches the window to `saveslot.desktop` (`StartupWMClass`, and with it the
            // icon) by this name; without it the taskbar shows a generic icon.
            app_id: Some("saveslot".into()),
            ..TitleBar::window_options()
        };
        let window = gpui_kit::open_window(options, cx, move |window, cx| {
            theme::init_theme(
                window,
                theme::initial_dark(user_settings.general.theme),
                cx,
            );
            theme::apply_ui_scale(cx, user_settings.general.ui_font_percent);
            let view = cx.new(|cx| AppView::new(window, cx));
            window.on_next_frame(move |_, _| perf::since("start", started));
            // The splash is an animation: with reduce motion on it is not played at all.
            if user_settings.general.splash_screen && !user_settings.general.reduce_motion {
                view.update(cx, |v, cx| v.show_splash(window, cx));
            }
            if let Some(why) = loaded_settings.notice.clone().or(db_notice.clone()) {
                let view = view.clone();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |_, cx| {
                        notify(
                            window,
                            cx,
                            Notice::new(Severity::Warning, "Settings were reset", why),
                        );
                    });
                });
            }
            for why in keymap_notices.clone() {
                let view = view.clone();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |_, cx| {
                        let title = crate::i18n::t!("keymap-notice-title");
                        notify(window, cx, Notice::new(Severity::Warning, title, why));
                    });
                });
            }
            if loaded_settings.moved_to_pixel {
                let view = view.clone();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |_, cx| {
                        notify(
                            window,
                            cx,
                            Notice::new(
                                Severity::Info,
                                "SaveSlot has a new look",
                                "Your theme moved from SaveSlot Pastel to SaveSlot Pixel. To go back, pick SaveSlot Pastel in Settings \u{2192} Appearance.",
                            ),
                        );
                    });
                });
            }
            if !pending_crashes.is_empty() {
                let n = pending_crashes.len();
                let store = cx.global::<AppState>().store.clone();
                for p in &pending_crashes {
                    let _ = store.acknowledge_crash(p);
                }
                // Root does not exist yet inside the build closure; show the notice right after.
                let view = view.clone();
                window.defer(cx, move |window, cx| {
                    view.update(cx, |v, cx| v.show_crash_notice(window, cx, n));
                });
            }
            cx.new(|cx| Root::new(view, window, cx))
        })
        .expect("failed to open window");
        let _ = window;

        // App quit: flush state, then stop the driver runtime within 2 s (design §6.2).
        cx.on_app_quit(move |cx| {
            if perf::enabled() {
                let summary = perf::summary();
                tracing::info!("performance summary\n{summary}");
                eprintln!("{summary}");
            }
            cx.global::<AppState>().shut_down();
            async {}
        })
        .detach();
        cx.activate(true);
    });
}

/// The application menu. macOS shows it in the menu bar; elsewhere the same actions are on the
/// toolbar buttons and the shortcut list (F1). `runs` is false while the open data source has no
/// server.
pub(crate) fn menus(runs: bool) -> Vec<gpui_kit::Menu> {
    use crate::actions::*;
    use gpui_kit::{Menu, MenuItem};
    let mut connection = vec![
        MenuItem::action("Open folder…", OpenFolder),
        MenuItem::action("Close workspace", CloseWorkspace),
        MenuItem::separator(),
        MenuItem::action("New query console", NewQueryTab),
        MenuItem::action("Refresh", Refresh),
    ];
    if runs {
        connection.push(MenuItem::action("Reconnect", Reconnect));
    }
    connection.push(MenuItem::action("Disconnect", Disconnect));
    vec![
        Menu {
            name: APP_NAME.into(),
            items: vec![
                MenuItem::action("About SaveSlot", ShowAbout),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "Connection".into(),
            items: connection,
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![MenuItem::action("Switch light / dark theme", ToggleTheme)],
            disabled: false,
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Keyboard shortcuts", ShowShortcuts),
                MenuItem::action("Report a bug…", ReportBug),
            ],
            disabled: false,
        },
    ]
}

#[cfg(test)]
mod menu_tests {
    #[test]
    fn the_menu_and_the_button_call_a_new_console_the_same() {
        let names: Vec<String> = super::menus(true)
            .into_iter()
            .flat_map(|m| m.items)
            .filter_map(|item| match item {
                gpui_kit::MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        assert!(names.iter().any(|n| n == "New query console"), "{names:?}");
    }
}
