//! Settings → External tools (ADR-104): the list, the form and what is written to `tools.toml`.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::external_tool::{ExternalTool, ToolOutput};
use saveslot_store::Store;

use crate::ddl_folder_ui_tests::{click, drawn};
use crate::keymap_ui_tests::tap;
use crate::notify::said_for_test;
use crate::query_ui_tests::fake_main_window;
use crate::settings_view::{Page, SettingsView, open_settings_page};
use crate::state::AppState;
use crate::tools_page::{Field, ToolsPage};

struct Tools {
    window: AnyWindowHandle,
    settings: Entity<SettingsView>,
    page: Entity<ToolsPage>,
    store: Store,
}

fn tool(name: &str) -> ExternalTool {
    ExternalTool {
        name: name.into(),
        program: "lint".into(),
        arguments: vec!["$FILE".into()],
        ..ExternalTool::default()
    }
}

/// Settings on the page, with `tools` in the file.
fn tools_page(cx: &mut TestAppContext, tools: &[ExternalTool]) -> Tools {
    let (window, _ws, _q) = fake_main_window(cx);
    let store = cx.read(|cx| cx.global::<AppState>().store.clone());
    store
        .change_tools(|doc| tools.iter().for_each(|t| doc.set(None, t)))
        .unwrap();
    let settings = cx
        .update_window(window, |_, w, cx| open_settings_page(Page::Tools, w, cx))
        .unwrap();
    cx.run_until_parked();
    let page = settings.read_with(cx, |s, _| s.tools_for_test());
    Tools {
        window,
        settings,
        page,
        store,
    }
}

impl Tools {
    fn click(&self, cx: &mut TestAppContext, name: &'static str) {
        click(cx, self.window, name, gpui_kit::MouseButton::Left);
    }

    fn fill(&self, cx: &mut TestAppContext, field: Field, text: &str) {
        cx.update_window(self.window, |_, w, cx| {
            self.page.update(cx, |p, cx| p.fill(field, text, w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn save(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| {
            self.settings.update(cx, |s, cx| s.save_for_test(w, cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn is_open(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    }

    fn changed(&self, cx: &mut TestAppContext) -> usize {
        self.page.read_with(cx, |p, _| p.changed())
    }

    fn saved(&self) -> Vec<ExternalTool> {
        let loaded = self.store.load_tools();
        assert!(loaded.notes.is_empty(), "{:?}", loaded.notes);
        loaded.tools
    }

    fn names(&self) -> Vec<String> {
        self.saved().into_iter().map(|t| t.name).collect()
    }
}

#[gpui_kit::test]
fn a_tool_is_added_and_saved(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[]);
    t.click(cx, "tools-add");
    // Nothing is in it yet, so there is nothing to save.
    assert_eq!(t.changed(cx), 0);
    t.fill(cx, Field::Name, "Format");
    t.fill(cx, Field::Program, "/opt/homebrew/bin/pg_format");
    t.fill(cx, Field::Arguments, "--keyword-case\n2\n$FILE");
    t.fill(cx, Field::Folder, "$FILE_DIR");
    t.click(cx, "tools-output-console");
    assert_eq!(t.changed(cx), 1);
    assert_eq!(t.saved(), [], "only Save writes");
    t.save(cx);
    assert!(!t.is_open(cx));
    assert_eq!(
        t.saved(),
        [ExternalTool {
            name: "Format".into(),
            program: "/opt/homebrew/bin/pg_format".into(),
            arguments: ["--keyword-case", "2", "$FILE"].map(String::from).into(),
            folder: "$FILE_DIR".into(),
            output: ToolOutput::Console,
        }]
    );
}

#[gpui_kit::test]
fn each_line_is_one_argument(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[tool("Lint")]);
    t.fill(cx, Field::Arguments, "a b\n\n\"c\"");
    t.save(cx);
    assert_eq!(t.saved()[0].arguments, ["a b", "\"c\""]);
}

/// An empty argument can only be written by hand. The form has no line for it.
#[gpui_kit::test]
fn looking_at_a_tool_changes_nothing(cx: &mut TestAppContext) {
    let by_hand = ExternalTool {
        arguments: vec![String::new(), "x ".into()],
        ..tool("By hand")
    };
    let t = tools_page(cx, &[by_hand, tool("Lint")]);
    t.click(cx, "tool-1");
    t.click(cx, "tool-0");
    assert_eq!(t.changed(cx), 0);
}

#[gpui_kit::test]
fn a_problem_is_shown_at_its_field_and_nothing_is_saved(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[tool("Lint"), tool("Format")]);
    let settings = t.store.config_dir.join("settings.toml");
    let before = std::fs::read(&settings).ok();
    cx.update_window(t.window, |_, w, cx| {
        t.settings.update(cx, |s, cx| {
            s.set_text_for_test("page_size", "123", w, cx);
        })
    })
    .unwrap();
    for (field, bad, good) in [
        (Field::Name, "format", "Lint"),
        (Field::Name, "", "Lint"),
        (Field::Program, "$FILE", "lint"),
        (Field::Program, "", "lint"),
        (Field::Arguments, "$HOME", "$FILE"),
        (Field::Arguments, "--password=hunter2", "$FILE"),
        (Field::Folder, "sql", ""),
        (Field::Folder, "$HOME/sql", ""),
    ] {
        t.fill(cx, field, bad);
        // Found from another page and another tool too.
        t.click(cx, "tool-1");
        t.settings
            .update(cx, |s, cx| s.show_page_for_test(Page::Data, cx));
        t.save(cx);
        assert!(t.is_open(cx), "{bad:?}");
        let marks = ["tools-bad-name", "tools-bad-program", "tools-bad-arguments"];
        let marks = [marks.as_slice(), &["tools-bad-folder"]].concat();
        let shown = drawn(cx, t.window, &marks);
        assert_eq!(shown, [marks[field as usize]], "{bad:?}");
        assert_eq!(t.saved(), [tool("Lint"), tool("Format")]);
        assert_eq!(std::fs::read(&settings).ok(), before, "{bad:?}");
        t.fill(cx, field, good);
    }
    t.save(cx);
    assert!(!t.is_open(cx));
    let said = cx.update(said_for_test).join("\n");
    assert!(!said.contains("hunter2"), "{said}");
}

#[gpui_kit::test]
fn a_tool_is_renamed_copied_and_deleted(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[tool("One"), tool("Two"), tool("Three")]);
    t.fill(cx, Field::Name, "First");
    t.click(cx, "tool-1");
    t.click(cx, "tools-remove");
    t.click(cx, "tool-1");
    t.click(cx, "tools-duplicate");
    assert_eq!(t.changed(cx), 3);
    t.save(cx);
    assert_eq!(t.names(), ["First", "Three", "Three copy"]);
}

#[gpui_kit::test]
fn two_tools_can_swap_their_names(cx: &mut TestAppContext) {
    let other = ExternalTool {
        program: "other".into(),
        ..tool("Two")
    };
    let t = tools_page(cx, &[tool("One"), other]);
    t.fill(cx, Field::Name, "Two");
    t.click(cx, "tool-1");
    t.fill(cx, Field::Name, "One");
    t.save(cx);
    let saved: Vec<_> = t.saved().into_iter().map(|t| (t.name, t.program)).collect();
    let expected = [("Two", "lint"), ("One", "other")];
    assert_eq!(saved, expected.map(|(n, p)| (n.into(), p.into())));
}

#[gpui_kit::test]
fn cancel_changes_nothing(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[tool("Lint")]);
    t.click(cx, "tools-remove");
    assert_eq!(t.changed(cx), 1);
    cx.simulate_keystrokes(t.window, "escape");
    cx.run_until_parked();
    assert!(!t.is_open(cx));
    assert_eq!(t.saved(), [tool("Lint")]);
}

#[gpui_kit::test]
fn a_tool_added_to_the_file_meanwhile_stays(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[tool("Lint")]);
    t.store
        .change_tools(|doc| doc.set(None, &tool("By hand")))
        .unwrap();
    t.fill(cx, Field::Name, "Check");
    t.click(cx, "tools-add");
    t.fill(cx, Field::Name, "by hand");
    t.fill(cx, Field::Program, "mine");
    t.save(cx);
    assert!(t.is_open(cx), "one of that name is there now");
    let said = cx.update(said_for_test).join("\n");
    assert!(said.contains("by hand"), "{said}");
    assert_eq!(t.names(), ["Lint", "By hand"]);
    t.fill(cx, Field::Name, "Mine");
    t.save(cx);
    assert_eq!(t.names(), ["Check", "By hand", "Mine"]);
}

#[gpui_kit::test]
fn what_is_wrong_with_the_file_is_shown(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    let store = cx.read(|cx| cx.global::<AppState>().store.clone());
    std::fs::create_dir_all(&store.config_dir).unwrap();
    let path = store.config_dir.join("tools.toml");
    std::fs::write(&path, "[[tool]\n").unwrap();
    let settings = cx
        .update_window(window, |_, w, cx| open_settings_page(Page::Tools, w, cx))
        .unwrap();
    assert_eq!(drawn(cx, window, &["tools-note-0"]), ["tools-note-0"]);
    // The other settings can still be saved.
    cx.update_window(window, |_, w, cx| {
        settings.update(cx, |s, cx| s.save_for_test(w, cx))
    })
    .unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "[[tool]\n");
    let said = cx.update(said_for_test).join("\n");
    assert!(!said.contains("tools.toml"), "{said}");
}

#[gpui_kit::test]
fn search_in_settings_finds_the_page(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[]);
    t.settings
        .update(cx, |s, cx| s.show_page_for_test(Page::Data, cx));
    cx.update_window(t.window, |_, w, cx| {
        t.settings
            .update(cx, |s, cx| s.search_for_test("external tools", w, cx))
    })
    .unwrap();
    t.click(cx, "open-external-tools");
    assert_eq!(drawn(cx, t.window, &["tools-add"]), ["tools-add"]);
}

#[gpui_kit::test]
fn it_works_with_the_keyboard(cx: &mut TestAppContext) {
    let t = tools_page(cx, &[]);
    t.click(cx, "tools-add");
    // The name has the focus. Behind the program is its button. Tab leaves the arguments too,
    // where Enter begins a line.
    for part in ["L i n t", "tab p g", "tab tab a enter b"] {
        tap(cx, t.window, part);
    }
    tap(cx, t.window, "tab / x");
    // Settings' own Enter does not close it from a field.
    assert!(t.is_open(cx));
    t.page.read_with(cx, |p, _| {
        let made = p.shown().unwrap();
        assert_eq!((made.name.as_str(), made.program.as_str()), ("Lint", "pg"));
        assert_eq!(made.arguments, ["a", "b"]);
        assert_eq!(made.folder, "/x");
    });
    tap(cx, t.window, "shift-tab c");
    let arguments = t
        .page
        .read_with(cx, |p, _| p.shown().unwrap().arguments.clone());
    assert!(arguments.concat().contains('c'), "{arguments:?}");
}
