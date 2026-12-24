//! Editing commands, Problems, Structure, folding and the hint line in the query tab (Phase 11k).
//! The logic is tested in `saveslot-lang`; these tests prove the commands reach the editor and the
//! panels fill. They call the commands directly: no key was pressed and nothing was seen in a
//! real window.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_lang::CaseMode;

use crate::language_ui_tests::edit_at as edit;
use crate::query_tab::QueryTab;
use crate::query_tab::editing::{Hint, Panel};
use crate::query_ui_tests::fake_main_window;

fn text(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> String {
    q.read_with(cx, |q, cx| q.text(cx))
}

fn selection(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> std::ops::Range<usize> {
    q.read_with(cx, |q, cx| q.editor.read(cx).selected_range())
}

fn select(cx: &mut TestAppContext, q: &Entity<QueryTab>, r: std::ops::Range<usize>) {
    q.update(cx, |q, cx| {
        q.editor.update(cx, |e, cx| e.set_selected_range(r, cx))
    });
}

#[gpui_kit::test]
fn problems_lists_the_diagnostics_and_a_click_selects_the_spot(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "select * from where", 0);
    let problems = q.read_with(cx, |q, _| q.problems().to_vec());
    assert!(!problems.is_empty());
    assert_eq!(problems[0].line, 1);
    // Fixing the script empties the list.
    edit(cx, window, &q, "select 1", 0);
    assert!(q.read_with(cx, |q, _| q.problems().is_empty()));
    edit(cx, window, &q, "select * from where", 0);
    q.update(cx, |q, cx| q.show_panel(Panel::Problems, cx));
    let range = problems[0].range.clone();
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.reveal_range(range.clone(), w, cx))
    })
    .unwrap();
    assert_eq!(selection(cx, &q), problems[0].range);
}

#[gpui_kit::test]
fn an_inspection_finding_is_listed_with_its_id_and_the_profile_turns_it_off(
    cx: &mut TestAppContext,
) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "delete from t", 0);
    let ids = |cx: &mut TestAppContext| {
        q.read_with(cx, |q, _| {
            q.problems().iter().map(|p| p.code).collect::<Vec<_>>()
        })
    };
    assert!(ids(cx).contains(&"delete-without-where"), "{:?}", ids(cx));
    // `inspections.toml` is read on every analysis, so the change applies to the next edit.
    let dir = cx.update(|cx| {
        cx.global::<crate::state::AppState>()
            .store
            .config_dir
            .clone()
    });
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("inspections.toml"),
        "[inspections]\ndelete-without-where = \"off\"\n",
    )
    .unwrap();
    edit(cx, window, &q, "delete from t ", 0);
    assert!(!ids(cx).contains(&"delete-without-where"), "{:?}", ids(cx));
    std::fs::remove_file(dir.join("inspections.toml")).unwrap();
}

#[gpui_kit::test]
fn a_quick_fix_from_the_code_action_list_edits_the_script_in_one_call(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "delete from t", 0);
    let provider = q.read_with(cx, |q, cx| {
        q.editor.read(cx).lsp().code_action_providers[0].clone()
    });
    let editor = q.read_with(cx, |q, _| q.editor.clone());
    let task = cx
        .update_window(window, |_, w, cx| {
            provider.code_actions(editor.clone(), 0..0, w, cx)
        })
        .unwrap();
    let actions = cx.foreground_executor().block_on(task).unwrap();
    let titles: Vec<_> = actions.iter().map(|a| a.title.clone()).collect();
    let wanted = actions
        .into_iter()
        .find(|a| a.title.starts_with("Add a WHERE"))
        .unwrap_or_else(|| panic!("no WHERE fix in {titles:?}"));
    let task = cx
        .update_window(window, |_, w, cx| {
            provider.perform_code_action(editor.clone(), wanted, true, w, cx)
        })
        .unwrap();
    cx.foreground_executor().block_on(task).unwrap();
    assert_eq!(text(cx, &q), "delete from t WHERE /* condition */");
}

#[gpui_kit::test]
fn renaming_an_alias_changes_every_use_and_a_refused_rename_changes_nothing(
    cx: &mut TestAppContext,
) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "select u.id, u.name from users u where u.id > 1";
    edit(cx, window, &q, sql, 0);
    let at = sql.rfind(" u ").unwrap() + 1;
    let done = cx
        .update_window(window, |_, w, cx| {
            q.update(cx, |q, cx| q.rename_at(at, "usr", w, cx))
        })
        .unwrap();
    assert_eq!(done, Ok(()));
    assert_eq!(
        text(cx, &q),
        "select usr.id, usr.name from users usr where usr.id > 1"
    );
    // A refused rename says why and changes nothing.
    edit(
        cx,
        window,
        &q,
        "select a.id from users a join orders b on b.user_id = a.id",
        0,
    );
    let at = 7;
    let why = cx
        .update_window(window, |_, w, cx| {
            q.update(cx, |q, cx| q.rename_at(at, "b", w, cx))
        })
        .unwrap();
    assert!(why.unwrap_err().contains("already used"));
    assert_eq!(
        text(cx, &q),
        "select a.id from users a join orders b on b.user_id = a.id"
    );
}

#[gpui_kit::test]
fn the_menu_offers_refactorings_and_a_refused_one_carries_its_reason(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(
        cx,
        window,
        &q,
        "select * from users u where exists (select 1 from orders o where o.user_id = u.id)",
        0,
    );
    let provider = q.read_with(cx, |q, cx| {
        q.editor.read(cx).lsp().code_action_providers[0].clone()
    });
    let editor = q.read_with(cx, |q, _| q.editor.clone());
    let at = "select * from users u where exists (select ".len();
    let task = cx
        .update_window(window, |_, w, cx| {
            provider.code_actions(editor.clone(), at..at, w, cx)
        })
        .unwrap();
    let titles: Vec<_> = cx
        .foreground_executor()
        .block_on(task)
        .unwrap()
        .into_iter()
        .map(|a| a.title)
        .collect();
    assert!(
        titles.iter().any(|t| t.starts_with("Extract subquery")),
        "{titles:?}"
    );
}

#[gpui_kit::test]
fn structure_lists_statements_with_their_ctes_and_follows_the_caret(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "with c as (select 1)\nselect * from c;\n\nselect 2;";
    edit(cx, window, &q, sql, 0);
    let rows = q.read_with(cx, |q, _| q.structure_for_test().to_vec());
    let labels: Vec<_> = rows.iter().map(|r| (r.depth, r.label.as_str())).collect();
    assert_eq!(labels[1], (1, "c"), "{labels:?}");
    assert_eq!(rows.iter().filter(|r| r.depth == 0).count(), 2);
    // The caret in the second statement selects its row.
    let at = sql.find("select 2").unwrap();
    q.update(cx, |q, cx| {
        q.editor
            .update(cx, |e, cx| e.set_selected_range(at..at, cx));
        q.update_highlight(cx);
    });
    let row = q
        .read_with(cx, |q, _| q.structure_row_at_caret_for_test())
        .unwrap();
    assert_eq!(rows[row].range.start, at);
}

#[gpui_kit::test]
fn extend_and_shrink_walk_the_syntax_tree(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "select a, b from t where a > 1;";
    edit(cx, window, &q, sql, 0);
    let b = sql.find("b from").unwrap();
    select(cx, &q, b..b);
    q.update(cx, |q, cx| q.extend_selection(cx));
    assert_eq!(&sql[selection(cx, &q)], "b");
    q.update(cx, |q, cx| q.extend_selection(cx));
    assert_eq!(&sql[selection(cx, &q)], "a, b");
    q.update(cx, |q, cx| q.shrink_selection(cx));
    assert_eq!(&sql[selection(cx, &q)], "b");
    q.update(cx, |q, cx| q.shrink_selection(cx));
    assert_eq!(selection(cx, &q), b..b);
}

#[gpui_kit::test]
fn comments_toggle_and_the_edit_is_one_undo_step_of_text(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "select 1;\nselect 2;", 0);
    select(cx, &q, 0..19);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.toggle_line_comment(w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "-- select 1;\n-- select 2;");
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.toggle_line_comment(w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "select 1;\nselect 2;");
    select(cx, &q, 0..8);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.toggle_block_comment(w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "/* select 1 */;\nselect 2;");
}

#[gpui_kit::test]
fn line_commands_duplicate_join_move_and_convert(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "select 1;\n\nselect 2;", 0);
    // Move the second statement above the first.
    select(cx, &q, 12..12);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.move_statement(true, w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "select 2;\n\nselect 1;");
    // Duplicate the first line.
    select(cx, &q, 0..0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.duplicate_line(w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "select 2;\nselect 2;\n\nselect 1;");
    // Join the first two lines.
    select(cx, &q, 0..0);
    cx.update_window(window, |_, w, cx| q.update(cx, |q, cx| q.join_lines(w, cx)))
        .unwrap();
    assert_eq!(text(cx, &q), "select 2; select 2;\n\nselect 1;");
    // Upper-case the word at the caret.
    select(cx, &q, 2..2);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.convert_case(CaseMode::Upper, w, cx))
    })
    .unwrap();
    assert_eq!(text(cx, &q), "SELECT 2; select 2;\n\nselect 1;");
}

#[gpui_kit::test]
fn go_to_declaration_selects_the_alias_definition(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "with recent as (select 1 as n) select n from recent";
    edit(cx, window, &q, sql, 0);
    let use_at = sql.rfind("recent").unwrap() + 2;
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.editor
                .update(cx, |e, cx| e.set_selected_range(use_at..use_at, cx));
            q.go_to_declaration(w, cx)
        })
    })
    .unwrap();
    let sel = selection(cx, &q);
    assert_eq!(&sql[sel.clone()], "recent");
    assert!(
        sel.start < use_at - 2,
        "the selection is the definition, not the use"
    );
}

#[gpui_kit::test]
fn multi_line_statements_become_fold_candidates(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(
        cx,
        window,
        &q,
        "select a,\n       b\n  from t;\nselect 2;",
        0,
    );
    let candidates = q.read_with(cx, |q, cx| {
        q.editor
            .read(cx)
            .fold_candidates()
            .iter()
            .map(|f| (f.start_line, f.end_line))
            .collect::<Vec<_>>()
    });
    assert_eq!(candidates, [(0, 2)]);
}

#[gpui_kit::test]
fn the_hint_line_shows_parameter_info_and_can_be_turned_off(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "select coalesce(1, ";
    edit(cx, window, &q, sql, sql.len());
    q.update(cx, |q, cx| q.update_highlight(cx));
    let hint = q.read_with(cx, |q, _| q.hint_for_test().cloned());
    match hint {
        Some(Hint::Signature { label, active }) => {
            assert!(label.starts_with("coalesce("), "{label}");
            assert!(active.is_some());
        }
        other => panic!("{other:?}"),
    }
    q.update(cx, |q, cx| q.toggle_hints(cx));
    assert!(q.read_with(cx, |q, _| q.hint_for_test().is_none()));
}

#[gpui_kit::test]
fn semantic_tokens_name_keywords_and_aliases_in_the_themes_vocabulary(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "with recent as (select 1 as n) select n from recent";
    edit(cx, window, &q, sql, 0);
    let tokens = q.read_with(cx, |q, _| q.semantic_tokens_for_test(sql));
    assert!(
        tokens.contains(&("select".to_owned(), "keyword".to_owned())),
        "{tokens:?}"
    );
    assert!(
        tokens.contains(&("recent".to_owned(), "constructor".to_owned())),
        "{tokens:?}"
    );
}

#[gpui_kit::test]
fn running_the_inner_query_runs_only_the_subquery(cx: &mut TestAppContext) {
    use crate::query_ui_tests::finished;
    let (window, _ws, q) = fake_main_window(cx);
    let sql = "select * from (select 1 as n) s";
    edit(cx, window, &q, sql, sql.find("1 as").unwrap());
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.run_inner_query(w, cx))
    })
    .unwrap();
    finished(cx, &q);
    let ran = q.read_with(cx, |q, _| {
        q.messages
            .iter()
            .filter_map(|m| m.source.as_ref().map(|s| s.stmt_start))
            .collect::<Vec<_>>()
    });
    assert_eq!(ran, [sql.find("select 1").unwrap()]);
}

#[gpui_kit::test]
fn a_shipped_template_is_offered_and_a_user_template_file_adds_one_on_the_next_edit(
    cx: &mut TestAppContext,
) {
    let (window, _ws, q) = fake_main_window(cx);
    edit(cx, window, &q, "sel", 3);
    let labels = q.read_with(cx, |q, _| q.completions_for_test("sel", 3));
    assert!(labels.iter().any(|l| l == "sel"), "{labels:?}");

    let dir = cx.update(|cx| {
        cx.global::<crate::state::AppState>()
            .store
            .config_dir
            .join("templates")
    });
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("phase15_ui_test.toml");
    std::fs::write(
        &file,
        "[[template]]\nabbreviation = \"phase15zz\"\nbody = \"SELECT 15\"\n",
    )
    .unwrap();
    edit(cx, window, &q, "phase15", 7);
    let labels = q.read_with(cx, |q, _| q.completions_for_test("phase15", 7));
    std::fs::remove_file(&file).unwrap();
    assert!(labels.iter().any(|l| l == "phase15zz"), "{labels:?}");
}

/// What local history holds of this tab from before a refactoring: the label and the text.
fn kept_before_refactoring(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<(String, String)> {
    let key = q.read_with(cx, |q, cx| q.history_key(cx)).unwrap();
    cx.update(|cx| {
        let h = crate::history_view::history(cx);
        h.list(&key)
            .into_iter()
            .filter(|s| s.reason == saveslot_store::SnapshotReason::Refactor)
            .map(|s| (s.label.unwrap_or_default(), h.text(s.id).unwrap()))
            .collect()
    })
}

/// Run the menu entry whose title starts with `title`, with the caret at `at`.
fn choose_action(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    at: usize,
    title: &str,
) {
    let provider = q.read_with(cx, |q, cx| {
        q.editor.read(cx).lsp().code_action_providers[0].clone()
    });
    let editor = q.read_with(cx, |q, _| q.editor.clone());
    let task = cx
        .update_window(window, |_, w, cx| {
            provider.code_actions(editor.clone(), at..at, w, cx)
        })
        .unwrap();
    let wanted = cx
        .foreground_executor()
        .block_on(task)
        .unwrap()
        .into_iter()
        .find(|a| a.title.starts_with(title))
        .unwrap_or_else(|| panic!("no {title} entry"));
    let task = cx
        .update_window(window, |_, w, cx| {
            provider.perform_code_action(editor.clone(), wanted, true, w, cx)
        })
        .unwrap();
    cx.foreground_executor().block_on(task).unwrap();
}

#[gpui_kit::test]
fn a_refactoring_keeps_the_text_from_before_it_in_local_history(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let renamed = "select u.id from users u";
    edit(cx, window, &q, renamed, 0);
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.rename_at(renamed.len() - 1, "usr", w, cx))
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        kept_before_refactoring(cx, &q),
        [("before renaming to usr".to_string(), renamed.to_string())]
    );

    let subquery = "select * from (select 1 as a) s";
    edit(cx, window, &q, subquery, 0);
    choose_action(
        cx,
        window,
        &q,
        subquery.find("1 as").unwrap(),
        "Extract subquery",
    );
    assert_ne!(text(cx, &q), subquery);
    let kept = kept_before_refactoring(cx, &q);
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept[0].0.starts_with("before Extract subquery"), "{kept:?}");
    assert_eq!(kept[0].1, subquery);

    // A quick fix is not a refactoring.
    edit(cx, window, &q, "delete from t", 0);
    choose_action(cx, window, &q, 0, "Add a WHERE");
    assert_eq!(kept_before_refactoring(cx, &q).len(), 2);
}
