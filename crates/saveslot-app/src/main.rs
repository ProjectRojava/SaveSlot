//! SaveSlot desktop application entry point (ADR-001: binary `saveslot`).

mod actions;
mod app_view;
mod connect;
mod connection_form;
mod connection_manager;
mod data_tab;
#[cfg(test)]
mod data_ui_tests;
#[cfg(test)]
mod edit_ui_tests;
mod form_model;
mod grid;
mod inspector;
mod keymap;
mod logging;
mod notify;
mod profile_connections;
mod query_tab;
#[cfg(test)]
mod query_ui_tests;
mod review;
mod sidebar;
mod state;
mod structure;
#[cfg(test)]
mod structure_ui_tests;
mod tabs;
mod theme;
#[cfg(test)]
mod ui_tests;
mod workspace;

use std::sync::Arc;

use gpui_kit::component::Root;
use gpui_kit::{
    AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size,
};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_store::{APP_NAME, Store};

use crate::app_view::AppView;
use crate::state::{AppState, Settings};

fn main() {
    let verbose = std::env::args().any(|a| a == "--verbose" || a == "-v");
    let store = Store::from_env().unwrap_or_else(|| {
        let tmp = std::env::temp_dir().join("saveslot");
        Store::new(tmp.join("config"), tmp.join("data"))
    });
    let _log_guard = logging::init_logging(&store.log_dir(), verbose);
    logging::install_panic_hook(store.crash_dir());
    if std::env::args().any(|a| a == "--force-panic") {
        panic!("forced panic (--force-panic, Phase 0 crash-handler check)");
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting {APP_NAME}");

    let runtime = Arc::new(DriverRuntime::with_defaults().expect("failed to start driver runtime"));
    let demo_session = SessionHandle::fake(&runtime);
    let (secrets, keychain_persistent) =
        saveslot_store::open_secret_store(saveslot_store::KEYCHAIN_SERVICE);
    let pending_crashes = store.pending_crashes();
    let saved = store.load_state();
    let window_state = saved.window.unwrap_or_default();
    let saved_dark = saved.dark_mode;

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.run(move |cx| {
        gpui_kit::init(cx);
        cx.set_global(AppState {
            store: store.clone(),
            settings: Settings { state: saved },
            runtime: runtime.clone(),
            demo_session,
            secrets: Arc::from(secrets),
            keychain_persistent,
            session_secrets: Arc::new(saveslot_store::MemorySecretStore::new()),
            history: Arc::new(store.history(saveslot_store::DEFAULT_MAX_ENTRIES)),
        });
        keymap::bind_keys(cx);

        let bounds = Bounds::new(
            point(px(window_state.x), px(window_state.y)),
            size(px(window_state.width), px(window_state.height)),
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let window = gpui_kit::open_window(options, cx, move |window, cx| {
            theme::init_theme(window, saved_dark, cx);
            let view = cx.new(|cx| AppView::new(window, cx));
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
            cx.global::<AppState>().flush();
            cx.global::<AppState>()
                .runtime
                .shutdown(std::time::Duration::from_secs(2));
            async {}
        })
        .detach();
        cx.activate(true);
    });
}
