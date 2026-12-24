//! Go to File and Go to Symbol over the workspace index.

use std::fs;

use gpui_kit::{AppContext as _, Entity, TestAppContext};

use crate::files_ui_tests::{Files, files_app};
use crate::palette::{PaletteTab, SearchPalette, Target};
use crate::ui_tests::wait_for;

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("reports")).unwrap();
    fs::write(
        dir.path().join("reports/monthly_sales.sql"),
        "-- ünïcode\r\nSELECT 1;\r\nCREATE VIEW sales_by_month AS SELECT * FROM sales;\r\n",
    )
    .unwrap();
    fs::write(dir.path().join("setup.sql"), "CREATE TABLE sales (id int);").unwrap();
    dir
}

fn indexed(cx: &mut TestAppContext) {
    wait_for(cx, "the index", |cx| {
        cx.update(|cx| {
            crate::workspace_state::current(cx).is_some_and(|w| w.read(cx).index().is_some())
        })
    });
}

fn search(cx: &mut TestAppContext, f: &Files, tab: PaletteTab, q: &str) -> Entity<SearchPalette> {
    let palette = cx
        .update_window(f.window, |_, w, cx| {
            f.main.update(cx, |m, cx| m.open_search(tab, w, cx))
        })
        .unwrap();
    cx.update_window(f.window, |_, w, cx| {
        palette.update(cx, |p, cx| p.set_query_for_test(q, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    palette
}

fn titles(cx: &mut TestAppContext, p: &Entity<SearchPalette>) -> Vec<String> {
    p.read_with(cx, |p, _| p.results_for_test())
        .into_iter()
        .map(|r| r.0)
        .collect()
}

fn choose(cx: &mut TestAppContext, p: &Entity<SearchPalette>) {
    p.update(cx, |p, cx| p.choose_for_test(0, cx));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn go_to_file_opens_the_match(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    indexed(cx);
    let all = search(cx, &f, PaletteTab::Files, "");
    assert_eq!(titles(cx, &all), ["setup.sql", "reports/monthly_sales.sql"]);
    f.key(cx, "escape");
    let p = search(cx, &f, PaletteTab::Files, "mosal");
    assert_eq!(titles(cx, &p), ["reports/monthly_sales.sql"]);
    choose(cx, &p);
    let q = f.tab(cx);
    q.read_with(cx, |q, _| {
        let path = &q.file().expect("a file tab").path;
        assert!(path.ends_with("reports/monthly_sales.sql"), "{path:?}");
    });
}

#[gpui_kit::test]
fn go_to_symbol_lands_on_the_line(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    indexed(cx);
    let p = search(cx, &f, PaletteTab::Symbols, "by_month");
    let found = p.read_with(cx, |p, _| p.results_for_test());
    assert!(matches!(&found[0].1, Target::Symbol { .. }), "{found:?}");
    choose(cx, &p);
    let q = f.tab(cx);
    let (text, caret) = q.read_with(cx, |q, cx| q.draft_text(cx));
    assert!(
        text[caret..].starts_with("sales_by_month"),
        "caret at {caret}: {:?}",
        &text[caret..]
    );
}

#[gpui_kit::test]
fn files_that_appear_later_are_found(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    indexed(cx);
    let p = search(cx, &f, PaletteTab::Files, "later");
    assert!(titles(cx, &p).is_empty());
    fs::write(dir.path().join("later.sql"), "select 1;").unwrap();
    wait_for(cx, "the new file", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        titles(cx, &p) == ["later.sql"]
    });
}

#[gpui_kit::test]
fn the_tabs_are_empty_without_a_workspace(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    for tab in [PaletteTab::Files, PaletteTab::Symbols] {
        let p = search(cx, &f, tab, "sql");
        assert!(titles(cx, &p).is_empty());
        f.key(cx, "escape");
    }
}
