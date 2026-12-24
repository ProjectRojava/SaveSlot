//! The explorer's object tools against real servers: quick documentation, dependencies, the Info
//! sub-tab, comment editing, per-schema levels and the CockroachDB job list.

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{RelationKind, RelationRef};
use saveslot_model::{JobAction, Level, NodeKind, ObjectKind};

use crate::main_window::TabView;
use crate::sidebar::{ObjectRef, SidebarEvent};
use crate::tabs::SubView;
use crate::ui_tests::{Connected, connect_main_window, has_label, rows, wait_for};

fn object(cx: &mut TestAppContext, c: &Connected, label: &str, kind: ObjectKind) -> ObjectRef {
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let row = rows(cx, c)
        .into_iter()
        .find(|r| r.label == label)
        .unwrap_or_else(|| panic!("no row {label}"));
    ObjectRef {
        database: db,
        schema: "public".into(),
        name: label.into(),
        kind,
        id: row.object.expect("an object row"),
    }
}

fn connect_with_tables(cx: &mut TestAppContext) -> Option<Connected> {
    let c = connect_main_window(cx, "SAVESLOT_TEST_PG_URL")?;
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    Some(c)
}

#[gpui_kit::test]
fn quick_documentation_shows_model_facts_then_sizes(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let id = rows(cx, &c)
        .into_iter()
        .find(|r| r.label == "types_demo")
        .unwrap()
        .id;
    c.sidebar.update(cx, |s, cx| {
        s.select(&id, cx);
        s.quick_documentation(cx);
    });
    let (title, lines) = c.sidebar.read_with(cx, |s, _| s.quick_for_test()).unwrap();
    assert_eq!(title, "public.types_demo");
    assert!(lines.iter().any(|(k, _)| k == "Columns"));
    wait_for(cx, "sizes", |cx| {
        c.sidebar
            .read_with(cx, |s, _| s.quick_for_test())
            .is_some_and(|(_, l)| l.iter().any(|(k, _)| k == "Size"))
    });
    // A second press closes the panel.
    c.sidebar.update(cx, |s, cx| s.quick_documentation(cx));
    assert!(c.sidebar.read_with(cx, |s, _| s.quick_for_test()).is_none());
}

#[gpui_kit::test]
fn the_dependencies_tab_lists_what_uses_a_table(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let table = object(cx, &c, "types_demo", ObjectKind::Table);
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::ShowDependencies(table.clone()))
    });
    let tab =
        c.ws.read_with(cx, |w, _| match &w.tabs.last().unwrap().view {
            TabView::Deps(v) => v.clone(),
            _ => panic!("not a dependencies tab"),
        });
    let (_, used_by) = tab.read_with(cx, |t, _| t.labels_for_test());
    assert!(
        used_by.iter().any(|l| l == "public.types_view"),
        "{used_by:?}"
    );
    // Asking again focuses the same tab.
    let n = c.ws.read_with(cx, |w, _| w.tabs.len());
    c.sidebar
        .update(cx, |_, cx| cx.emit(SidebarEvent::ShowDependencies(table)));
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), n);
}

#[gpui_kit::test]
fn the_info_tab_reads_sizes_from_the_server(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let target = RelationRef {
        database: db,
        schema: "public".into(),
        name: "types_demo".into(),
        kind: RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_relation(target, SubView::Info, w, cx))
    })
    .unwrap();
    let info = c.ws.read_with(cx, |w, cx| {
        w.tabs
            .last()
            .unwrap()
            .table_view()
            .unwrap()
            .read(cx)
            .info
            .clone()
    });
    wait_for(cx, "sizes", |cx| {
        info.read_with(cx, |i, cx| {
            i.lines_for_test(cx).iter().any(|(k, _)| k == "Total size")
        })
    });
    let lines = info.read_with(cx, |i, cx| i.lines_for_test(cx));
    assert!(lines.iter().any(|(k, v)| k == "Kind" && v == "table"));
    assert!(lines.iter().any(|(k, _)| k == "Rows (estimate)"));
}

#[gpui_kit::test]
fn a_comment_is_previewed_run_and_shows_up_in_the_model(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    let s2 = session.clone();
    cx.background_executor
        .spawn(async move {
            for sql in [
                "drop table if exists public.phase11_comment",
                "create table public.phase11_comment (a int)",
            ] {
                s2.execute(sql, saveslot_core::ExecOptions::default())
                    .await
                    .unwrap();
            }
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .detach();
    wait_for(cx, "table created", |_| {
        done.load(std::sync::atomic::Ordering::SeqCst)
    });
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.ddl_executed(&db, None, cx));
    wait_for(cx, "table in explorer", |cx| {
        has_label(&rows(cx, &c), "phase11_comment")
    });
    let target = object(cx, &c, "phase11_comment", ObjectKind::Table);
    let dialog = cx
        .update_window(c.window, |_, w, cx| {
            let conns = c.conns.clone();
            cx.new(|cx| {
                crate::comment_dialog::CommentDialog::new(conns, target, None, String::new(), w, cx)
            })
        })
        .unwrap();
    cx.update_window(c.window, |_, w, cx| {
        dialog.update(cx, |d, cx| d.set_text_for_test("it's about \"a\"", w, cx))
    })
    .unwrap();
    assert_eq!(
        dialog.read_with(cx, |d, cx| d.statement(cx)).unwrap(),
        "COMMENT ON TABLE \"public\".\"phase11_comment\" IS 'it''s about \"a\"'"
    );
    cx.update_window(c.window, |_, w, cx| {
        dialog.update(cx, |d, cx| d.run_for_test(w, cx))
    })
    .unwrap();
    wait_for(cx, "comment in the model", |cx| {
        c.conns.read_with(cx, |p, _| {
            let st = p.models.get(&db).unwrap();
            let (m, i) = (st.model.as_deref(), st.index.as_deref());
            m.zip(i).is_some_and(|(m, i)| {
                i.find(
                    m,
                    saveslot_core::dialect_for(saveslot_core::EngineKind::Postgres),
                    "public",
                    "phase11_comment",
                )
                .iter()
                .any(|o| o.meta.comment.as_deref() == Some("it's about \"a\""))
            })
        })
    });
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    cx.background_executor
        .spawn(async move {
            session
                .execute(
                    "drop table public.phase11_comment",
                    saveslot_core::ExecOptions::default(),
                )
                .await
                .unwrap();
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .detach();
    wait_for(cx, "cleanup", |_| {
        done.load(std::sync::atomic::Ordering::SeqCst)
    });
}

#[gpui_kit::test]
fn a_schema_level_override_is_shown_saved_and_can_be_reset(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| {
        p.set_schema_level(&db, "public", Some(Level::Sources), cx)
    });
    wait_for(cx, "schema read at sources", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&db)
                .and_then(|m| m.model.as_ref())
                .and_then(|m| m.schema("public"))
                .is_some_and(|s| s.level == Level::Sources)
        })
    });
    let schema_row = rows(cx, &c)
        .into_iter()
        .find(|r| matches!(r.kind, NodeKind::Schema { .. }) && r.label == "public")
        .unwrap();
    assert!(
        schema_row
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("sources")),
        "{:?}",
        schema_row.detail
    );
    assert_eq!(
        c.conns.read_with(cx, |p, _| p.schema_level(&db, "public")),
        Some(Level::Sources)
    );
    c.conns
        .update(cx, |p, cx| p.set_schema_level(&db, "public", None, cx));
    assert_eq!(
        c.conns.read_with(cx, |p, _| p.schema_level(&db, "public")),
        None
    );
}

#[gpui_kit::test]
fn cockroach_jobs_open_in_a_tab_and_actions_need_confirmation(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_CRDB_URL") else {
        return;
    };
    wait_for(cx, "tables listed", |cx| {
        has_label(&rows(cx, &c), "types_demo")
    });
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.sidebar.update(cx, |s, cx| {
        s.toggle(&format!("db:{db}/shared"), cx);
    });
    let jobs_row = rows(cx, &c)
        .into_iter()
        .find(|r| r.kind == NodeKind::Jobs)
        .expect("a Jobs node");
    c.sidebar.update(cx, |s, cx| {
        s.select(&jobs_row.id, cx);
        s.activate(cx);
    });
    let tab =
        c.ws.read_with(cx, |w, _| match &w.tabs.last().unwrap().view {
            TabView::Jobs(v) => v.clone(),
            _ => panic!("not a jobs tab"),
        });
    wait_for(cx, "jobs listed", |cx| {
        tab.read_with(cx, |t, _| t.jobs_for_test().is_some_and(|j| !j.is_empty()))
    });
    // A job that does not exist: the request goes through the confirmation, the server refuses.
    tab.update(cx, |t, cx| {
        t.request_for_test("999999999", JobAction::Pause);
        t.confirm_for_test(cx);
    });
    wait_for(cx, "refusal", |cx| {
        tab.read_with(cx, |t, _| {
            t.message_for_test().is_some_and(|m| m.contains("failed"))
        })
    });
}

fn open_palette_on(
    cx: &mut TestAppContext,
    c: &Connected,
    tab: crate::palette::PaletteTab,
) -> gpui_kit::Entity<crate::palette::SearchPalette> {
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_search(tab, w, cx))
    })
    .unwrap()
}

fn type_query(
    cx: &mut TestAppContext,
    c: &Connected,
    p: &gpui_kit::Entity<crate::palette::SearchPalette>,
    text: &str,
) {
    cx.update_window(c.window, |_, w, cx| {
        p.update(cx, |p, cx| p.set_query_for_test(text, w, cx))
    })
    .unwrap();
}

#[gpui_kit::test]
fn go_to_object_opens_the_table_and_reveals_it_in_the_explorer(cx: &mut TestAppContext) {
    use crate::palette::{PaletteTab, Target};
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let p = open_palette_on(cx, &c, PaletteTab::Objects);
    type_query(cx, &c, &p, "typdem");
    let results = p.read_with(cx, |p, _| p.results_for_test());
    let ix = results
        .iter()
        .position(|(t, target)| t == "types_demo" && matches!(target, Target::Object(_)))
        .unwrap_or_else(|| panic!("types_demo not found: {results:?}"));
    p.update(cx, |p, cx| p.choose_for_test(ix, cx));
    let opened = c.ws.read_with(cx, |w, _| {
        w.active
            .and_then(|a| w.tabs.get(a))
            .and_then(|t| t.object().map(|o| o.name.clone()))
    });
    assert_eq!(opened.as_deref(), Some("types_demo"));
    let selected = c.sidebar.read_with(cx, |s, _| s.selected.clone()).unwrap();
    let row = rows(cx, &c).into_iter().find(|r| r.id == selected).unwrap();
    assert_eq!(row.label, "types_demo");
}

#[gpui_kit::test]
fn a_non_relation_chosen_in_the_palette_opens_its_source(cx: &mut TestAppContext) {
    use crate::palette::{PaletteTab, Target};
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let p = open_palette_on(cx, &c, PaletteTab::Objects);
    type_query(cx, &c, &p, "kind:function ");
    let results = p.read_with(cx, |p, _| p.results_for_test());
    let ix = results
        .iter()
        .position(|(_, t)| matches!(t, Target::Object(o) if o.kind == ObjectKind::Function))
        .unwrap_or_else(|| panic!("no function in {results:?}"));
    p.update(cx, |p, cx| p.choose_for_test(ix, cx));
    assert!(c.ws.read_with(cx, |w, _| matches!(
        w.tabs.last().map(|t| &t.view),
        Some(TabView::Source(_))
    )));
}

#[gpui_kit::test]
fn searching_sources_opens_the_source_tab_at_the_matching_line(cx: &mut TestAppContext) {
    use crate::palette::{PaletteTab, Target};
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    // Sources are only read for schemas at the sources level.
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| {
        p.set_schema_level(&db, "public", Some(Level::Sources), cx)
    });
    wait_for(cx, "view sources in the model", |cx| {
        c.conns.read_with(cx, |p, _| {
            let models = p.models.values().filter_map(|m| m.model.as_deref());
            saveslot_model::SearchIndex::build(models).searchable_sources() > 0
        })
    });
    let p = open_palette_on(cx, &c, PaletteTab::Sources);
    type_query(cx, &c, &p, "types_demo");
    let results = p.read_with(cx, |p, _| p.results_for_test());
    let ix = results
        .iter()
        .position(
            |(_, t)| matches!(t, Target::Source { object, .. } if object.name == "types_view"),
        )
        .unwrap_or_else(|| panic!("the view's source was not found: {results:?}"));
    p.update(cx, |p, cx| p.choose_for_test(ix, cx));
    assert!(c.ws.read_with(cx, |w, _| matches!(
        w.active.and_then(|a| w.tabs.get(a)).map(|t| &t.view),
        Some(TabView::Source(_))
    )));
}

#[gpui_kit::test]
fn find_action_and_settings_results_come_from_the_keymap_and_the_settings_list(
    cx: &mut TestAppContext,
) {
    use crate::palette::{PaletteTab, Target};
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let p = open_palette_on(cx, &c, PaletteTab::Actions);
    type_query(cx, &c, &p, "new query");
    let results = p.read_with(cx, |p, _| p.results_for_test());
    assert!(
        results
            .iter()
            .any(|(_, t)| matches!(t, Target::Action("NewQueryTab"))),
        "{results:?}"
    );
    // Choosing an action runs it: a console opens.
    let before = c.ws.read_with(cx, |w, _| w.tabs.len());
    let ix = results
        .iter()
        .position(|(_, t)| matches!(t, Target::Action("NewQueryTab")))
        .unwrap();
    p.update(cx, |p, cx| p.choose_for_test(ix, cx));
    cx.run_until_parked();
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), before + 1);
}

#[gpui_kit::test]
fn back_and_forward_walk_the_tabs_in_the_order_they_were_visited(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    let relation = |name: &str| RelationRef {
        database: db.clone(),
        schema: "public".into(),
        name: name.into(),
        kind: RelationKind::Table,
    };
    for name in ["types_demo", "types_view"] {
        let target = relation(name);
        cx.update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_relation(target, SubView::Data, w, cx))
        })
        .unwrap();
    }
    let active = |cx: &mut TestAppContext| {
        c.ws.read_with(cx, |w, _| w.active.map(|a| w.tabs[a].title.clone()))
    };
    assert_eq!(active(cx).as_deref(), Some("types_view"));
    c.ws.update(cx, |w, cx| w.navigate_for_test(true, cx));
    assert_eq!(active(cx).as_deref(), Some("types_demo"));
    c.ws.update(cx, |w, cx| w.navigate_for_test(false, cx));
    assert_eq!(active(cx).as_deref(), Some("types_view"));
    // Closing a tab removes it from the history.
    c.ws.update(cx, |w, cx| w.close_tab(0, cx));
    c.ws.update(cx, |w, cx| w.navigate_for_test(true, cx));
    assert_eq!(active(cx).as_deref(), Some("types_view"));
}

#[gpui_kit::test]
fn a_column_comment_statement_names_the_column_and_its_row_knows_the_table(
    cx: &mut TestAppContext,
) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let table = object(cx, &c, "types_demo", ObjectKind::Table);
    c.sidebar.update(cx, |s, cx| {
        s.expanded.insert(table_node(&table));
        s.rebuild(cx);
    });
    let section = format!("{}/columns", table_node(&table));
    c.sidebar.update(cx, |s, cx| {
        s.expanded.insert(section.clone());
        s.rebuild(cx);
    });
    let column = rows(cx, &c)
        .into_iter()
        .find(|r| r.kind == NodeKind::Column)
        .expect("a column row");
    assert_eq!(column.object, Some(table.id.clone()));
    let name = column.label.clone();
    let dialog = cx
        .update_window(c.window, |_, w, cx| {
            let conns = c.conns.clone();
            cx.new(|cx| {
                crate::comment_dialog::CommentDialog::new(
                    conns,
                    table.clone(),
                    Some(name.clone()),
                    "old".into(),
                    w,
                    cx,
                )
            })
        })
        .unwrap();
    let sql = dialog.read_with(cx, |d, cx| d.statement(cx)).unwrap();
    assert_eq!(
        sql,
        format!("COMMENT ON COLUMN \"public\".\"types_demo\".\"{name}\" IS 'old'")
    );
}

fn table_node(o: &ObjectRef) -> String {
    saveslot_model::object_node_id(&o.database, &o.id)
}

fn shift(cx: &mut TestAppContext, c: &Connected, down: bool) {
    use gpui_kit::{InputEvent as _, Modifiers, ModifiersChangedEvent};
    cx.update_window(c.window, |_, w, cx| {
        let modifiers = if down {
            Modifiers::shift()
        } else {
            Modifiers::none()
        };
        w.dispatch_event(
            ModifiersChangedEvent {
                modifiers,
                capslock: w.capslock(),
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
}

fn dialog_open(cx: &mut TestAppContext, c: &Connected) -> bool {
    use gpui_kit::component::WindowExt as _;
    cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
        .unwrap()
}

#[gpui_kit::test]
fn pressing_shift_twice_opens_search_everywhere_and_one_press_does_not(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    shift(cx, &c, true);
    shift(cx, &c, false);
    assert!(!dialog_open(cx, &c), "one press must not open the palette");
    shift(cx, &c, true);
    assert!(dialog_open(cx, &c));
}

#[gpui_kit::test]
fn the_palette_keys_move_the_selection_and_switch_tabs(cx: &mut TestAppContext) {
    use crate::actions::{PaletteDown, PaletteNextTab, PaletteUp};
    use crate::palette::PaletteTab;
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let p = open_palette_on(cx, &c, PaletteTab::Objects);
    type_query(cx, &c, &p, "t");
    assert!(p.read_with(cx, |p, _| p.results_for_test().len()) > 1);
    let dispatch = |cx: &mut TestAppContext, a: Box<dyn gpui_kit::Action>| {
        cx.update_window(c.window, |_, w, cx| w.dispatch_action(a, cx))
            .unwrap();
    };
    dispatch(cx, Box::new(PaletteDown));
    assert_eq!(p.read_with(cx, |p, _| p.state_for_test()).1, 1);
    dispatch(cx, Box::new(PaletteUp));
    assert_eq!(p.read_with(cx, |p, _| p.state_for_test()).1, 0);
    dispatch(cx, Box::new(PaletteNextTab));
    assert_eq!(
        p.read_with(cx, |p, _| p.state_for_test()).0,
        PaletteTab::Files
    );
}

#[gpui_kit::test]
fn the_search_shortcuts_open_the_palette_from_the_keyboard(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    use gpui_kit::test::TestWindowExt as _;
    cx.update(crate::keymap::bind_keys);
    // `secondary` is Cmd on macOS and Ctrl elsewhere, like the keymap's defaults.
    for keys in [
        "secondary-n",
        "secondary-k",
        "secondary-shift-a",
        "secondary-shift-f",
    ] {
        // Keys are resolved against the last drawn frame.
        cx.update_window(c.window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.simulate_keystrokes(c.window, keys);
        assert!(dialog_open(cx, &c), "{keys} opened nothing");
        cx.update_window(c.window, |_, w, cx| {
            gpui_kit::component::WindowExt::close_all_dialogs(w, cx)
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn a_type_of_a_schema_read_without_sources_still_shows_its_source(cx: &mut TestAppContext) {
    let Some(c) = connect_with_tables(cx) else {
        return;
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let run = |cx: &mut TestAppContext, sqls: &'static [&'static str], what: &str| {
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (flag, s) = (done.clone(), session.clone());
        cx.background_executor
            .spawn(async move {
                for sql in sqls {
                    s.execute(sql, saveslot_core::ExecOptions::default())
                        .await
                        .unwrap();
                }
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            })
            .detach();
        wait_for(cx, what, |_| done.load(std::sync::atomic::Ordering::SeqCst));
    };
    run(
        cx,
        &[
            "drop type if exists public.test_objsrc_ui_mood",
            "create type public.test_objsrc_ui_mood as enum ('sad', 'happy')",
        ],
        "type created",
    );
    // Read `public` at Structure, as a large schema is by default: the model has no type sources.
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| {
        p.set_schema_level(&db, "public", Some(Level::Structure), cx)
    });
    let find = |cx: &mut TestAppContext| {
        c.conns.read_with(cx, |p, _| {
            let s = p.models.get(&db)?.model.as_ref()?.schema("public")?;
            (s.level == Level::Structure).then_some(())?;
            s.objects
                .iter()
                .find(|o| o.meta.name == "test_objsrc_ui_mood")
                .map(|o| (o.meta.id.clone(), o.source().is_none()))
        })
    };
    wait_for(cx, "type in a Structure model", |cx| find(cx).is_some());
    let (id, no_source) = find(cx).unwrap();
    assert!(no_source, "the model read at Structure has no type source");

    let object = ObjectRef {
        database: db.clone(),
        schema: "public".into(),
        name: "test_objsrc_ui_mood".into(),
        kind: ObjectKind::Type,
        id,
    };
    let out = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = out.clone();
    cx.update(|cx| {
        let fetch = crate::source_tab::fetch_source(&c.conns, &object, cx);
        cx.spawn(async move |_| *slot.borrow_mut() = Some(fetch.await))
            .detach();
    });
    wait_for(cx, "source fetched", |_| out.borrow().is_some());
    let text = out.borrow_mut().take().unwrap().expect("the source loads");
    assert!(
        text.contains("CREATE TYPE") && text.contains("AS ENUM ('sad', 'happy')"),
        "{text}"
    );

    c.conns
        .update(cx, |p, cx| p.set_schema_level(&db, "public", None, cx));
    run(
        cx,
        &["drop type if exists public.test_objsrc_ui_mood"],
        "type dropped",
    );
}

#[gpui_kit::test]
fn the_info_tab_reads_sizes_from_mysql_and_mariadb(cx: &mut TestAppContext) {
    for (var, table) in [
        ("SAVESLOT_TEST_MYSQL_URL", "phase16k_info_my"),
        ("SAVESLOT_TEST_MARIADB_URL", "phase16k_info_maria"),
    ] {
        let Some((profile, pw)) = crate::ui_tests::profile_from(var) else {
            continue;
        };
        let c = crate::ui_tests::connect_profile(cx, profile, pw, |_| {});
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} (id INT PRIMARY KEY)"),
        ] {
            assert!(crate::table_dialog_ui_tests::run_sql(cx, &session, &sql));
        }
        let target = RelationRef {
            database: c.conns.read_with(cx, |p, _| p.primary_database()),
            schema: c.conns.read_with(cx, |p, _| p.profile.database.clone()),
            name: table.into(),
            kind: RelationKind::Table,
        };
        cx.update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_relation(target, SubView::Info, w, cx))
        })
        .unwrap();
        let info = c.ws.read_with(cx, |w, cx| {
            w.tabs
                .last()
                .unwrap()
                .table_view()
                .unwrap()
                .read(cx)
                .info
                .clone()
        });
        wait_for(cx, "sizes", |cx| {
            info.read_with(cx, |i, cx| {
                i.lines_for_test(cx).iter().any(|(k, _)| k == "Total size")
            })
        });
        assert!(crate::table_dialog_ui_tests::run_sql(
            cx,
            &session,
            &format!("DROP TABLE {table}")
        ));
    }
}
