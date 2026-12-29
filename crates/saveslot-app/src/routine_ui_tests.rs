//! The routine editor (Phase 14j): a compile error lands on its line, what compiles is kept as a
//! version, Run asks for the arguments, and unsaved text is not dropped silently.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::{ConnectionProfile, EnvTag, SqliteOpenMode, SqliteSettings};
use saveslot_model::ObjectKind;

use crate::main_window::TabView;
use crate::routine_tab::RoutineTab;
use crate::sidebar::SidebarEvent;
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, wait_for};

fn editor(cx: &mut TestAppContext, c: &Connected) -> Entity<RoutineTab> {
    c.ws.read_with(cx, |w, _| {
        w.tabs
            .iter()
            .rev()
            .find_map(|t| match &t.view {
                TabView::Routine(v) => Some(v.clone()),
                _ => None,
            })
            .expect("a routine tab")
    })
}

fn start(cx: &mut TestAppContext, c: &Connected, schema: &str, kind: ObjectKind, table: &str) {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let (schema, table) = (schema.to_owned(), table.to_owned());
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::NewRoutine {
            database,
            schema,
            kind,
            table: Some(table),
        });
    });
    cx.run_until_parked();
}

fn compile(cx: &mut TestAppContext, tab: &Entity<RoutineTab>, text: &str) {
    tab.update(cx, |t, cx| {
        t.set_text_for_test(text, cx);
        t.compile(cx);
    });
    wait_for(cx, "compile", |cx| {
        tab.read_with(cx, |t, _| !t.is_running_for_test())
    });
}

fn function(body: &str) -> String {
    format!(
        "CREATE OR REPLACE FUNCTION phase14_ui_f.phase14_ui_fn(x integer)\nRETURNS integer\n\
         LANGUAGE plpgsql\nAS $$\nBEGIN\n    {body}\nEND\n$$"
    )
}

#[gpui_kit::test]
fn a_function_is_fixed_compiled_and_run(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let drop = "DROP FUNCTION IF EXISTS phase14_ui_f.phase14_ui_fn(integer)";
        assert!(run_sql(
            cx,
            &session,
            "CREATE SCHEMA IF NOT EXISTS phase14_ui_f"
        ));
        assert!(run_sql(cx, &session, drop));
        start(cx, &c, "phase14_ui_f", ObjectKind::Function, "unused");
        let tab = editor(cx, &c);
        assert!(tab.read_with(cx, |t, _| t.dirty()), "nothing is compiled");

        compile(cx, &tab, &function("RETURN x +;"));
        let (message, at) = tab
            .read_with(cx, |t, _| t.error_for_test())
            .expect("an error");
        assert_eq!(
            at.map(|a| a.line),
            Some(6),
            "{var}: the line of the mistake: {message}"
        );
        assert!(tab.read_with(cx, |t, _| t.dirty()));

        compile(cx, &tab, &function("RETURN x + 1;"));
        assert_eq!(tab.read_with(cx, |t, _| t.error_for_test()), None, "{var}");
        wait_for(cx, "the version", |cx| {
            tab.read_with(cx, |t, _| t.versions_for_test() == 1)
        });
        assert!(!tab.read_with(cx, |t, _| t.dirty()));
        compile(cx, &tab, &function("RETURN x + 2;"));
        wait_for(cx, "the second version", |cx| {
            tab.read_with(cx, |t, _| t.versions_for_test() == 2)
        });

        compile(cx, &tab, &function("RETURN x +;"));
        assert!(
            run_sql(
                cx,
                &session,
                "SELECT 1 / (phase14_ui_f.phase14_ui_fn(1) - 2)"
            ),
            "{var}: the function still answers"
        );
        assert!(
            !run_sql(
                cx,
                &session,
                "SELECT 1 / (phase14_ui_f.phase14_ui_fn(1) - 3)"
            ),
            "{var}: with the last definition that compiled"
        );

        // Closing with changes asks; the tab stays until the answer.
        tab.update(cx, |t, cx| {
            t.set_text_for_test(&function("RETURN x + 3;"), cx)
        });
        cx.run_until_parked();
        assert_eq!(c.ws.read_with(cx, |w, cx| w.uncompiled(cx)), 1);
        let tabs = c.ws.read_with(cx, |w, _| w.tabs.len());
        cx.update_window(c.window, |_, window, cx| {
            c.ws.update(cx, |w, cx| w.request_close_active_tab(window, cx));
        })
        .unwrap();
        assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), tabs);

        // The call is written once the schema has been read again.
        wait_for(cx, "the call", |cx| {
            tab.read_with(cx, |t, _| t.call_for_test().is_some())
        });
        let call = tab.read_with(cx, |t, _| t.call_for_test().map(str::to_owned));
        // Each server spells the type its own way.
        let call = call.expect("a function can be run");
        assert!(
            call.starts_with("SELECT \"phase14_ui_f\".\"phase14_ui_fn\"(:x::"),
            "{var}: {call}"
        );
        cx.update_window(c.window, |_, window, cx| {
            window.close_dialog(cx);
        })
        .unwrap();
        tab.update(cx, |t, cx| t.run_call(cx));
        wait_for(cx, "the arguments to be asked for", |cx| {
            cx.update_window(c.window, |_, window, cx| window.has_active_dialog(cx))
                .unwrap()
        });
        cx.update_window(c.window, |_, window, cx| {
            window.close_dialog(cx);
        })
        .unwrap();
        assert!(run_sql(cx, &session, drop));
    }
}

#[gpui_kit::test]
fn a_trigger_is_edited_with_its_function_beside_it(cx: &mut TestAppContext) {
    for var in ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"] {
        let Some(c) = connect_main_window(cx, var) else {
            eprintln!("SKIP: {var} not set");
            continue;
        };
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let clean = [
            "DROP TABLE IF EXISTS phase14_ui_t.phase14_ui_trt",
            "DROP FUNCTION IF EXISTS phase14_ui_t.phase14_ui_trf()",
        ];
        for sql in ["CREATE SCHEMA IF NOT EXISTS phase14_ui_t"]
            .into_iter()
            .chain(clean)
            .chain([
                "CREATE TABLE phase14_ui_t.phase14_ui_trt (n integer)",
                "CREATE FUNCTION phase14_ui_t.phase14_ui_trf() RETURNS trigger LANGUAGE plpgsql \
             AS $$ BEGIN RETURN NEW; END $$",
            ])
        {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        }
        start(
            cx,
            &c,
            "phase14_ui_t",
            ObjectKind::Trigger,
            "phase14_ui_trt",
        );
        let tab = editor(cx, &c);
        compile(
            cx,
            &tab,
            "CREATE OR REPLACE TRIGGER phase14_ui_tr BEFORE INSERT ON phase14_ui_t.phase14_ui_trt \
             FOR EACH ROW WHEN (((NEW).n) > 0) EXECUTE FUNCTION phase14_ui_t.phase14_ui_trf()",
        );
        assert_eq!(tab.read_with(cx, |t, _| t.error_for_test()), None, "{var}");
        wait_for(cx, "the trigger to be read back", |cx| {
            tab.read_with(cx, |t, _| t.object().is_some())
        });
        let trigger = tab
            .read_with(cx, |t, _| t.object())
            .expect("just waited for");
        cx.update_window(c.window, |_, window, cx| {
            c.ws.update(cx, |w, cx| w.request_close_active_tab(window, cx));
        })
        .unwrap();
        c.sidebar
            .update(cx, |_, cx| cx.emit(SidebarEvent::EditRoutine(trigger)));
        wait_for(cx, "both editors", |cx| {
            c.ws.read_with(cx, |w, _| {
                w.tabs
                    .iter()
                    .filter(|t| matches!(t.view, TabView::Routine(_)))
                    .count()
                    == 2
            })
        });
        let front = c.ws.read_with(cx, |w, _| {
            w.active
                .and_then(|a| w.tabs.get(a))
                .map(|t| t.title.clone())
        });
        assert_eq!(front.as_deref(), Some("phase14_ui_tr (edit)"), "{var}");
        // What the server writes compiles as it is.
        let tab = c.ws.read_with(cx, |w, _| {
            match w.active.and_then(|a| w.tabs.get(a)).map(|t| &t.view) {
                Some(TabView::Routine(v)) => v.clone(),
                _ => panic!("the trigger is in front"),
            }
        });
        wait_for(cx, "the definition", |cx| {
            tab.read_with(cx, |t, cx| t.text_for_test(cx).is_some())
        });
        let text = tab
            .read_with(cx, |t, cx| t.text_for_test(cx))
            .expect("just waited for");
        compile(cx, &tab, &text);
        assert_eq!(
            tab.read_with(cx, |t, _| t.error_for_test()),
            None,
            "{var}: {text}"
        );
        for sql in clean {
            assert!(run_sql(cx, &session, sql), "{var}: {sql}");
        }
    }
}

#[gpui_kit::test]
fn a_rule_the_server_wrote_compiles_again(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in [
        "CREATE SCHEMA IF NOT EXISTS phase14_ui_r",
        "DROP TABLE IF EXISTS phase14_ui_r.phase14_ui_rt",
        "CREATE TABLE phase14_ui_r.phase14_ui_rt (n integer)",
    ] {
        assert!(run_sql(cx, &session, sql), "{sql}");
    }
    start(cx, &c, "phase14_ui_r", ObjectKind::Rule, "phase14_ui_rt");
    let tab = editor(cx, &c);
    let template = tab
        .read_with(cx, |t, cx| t.text_for_test(cx))
        .expect("a template");
    compile(cx, &tab, &template);
    assert_eq!(tab.read_with(cx, |t, _| t.error_for_test()), None);
    wait_for(cx, "the rule to be read back", |cx| {
        tab.read_with(cx, |t, _| t.object().is_some())
    });
    let rule = tab
        .read_with(cx, |t, _| t.object())
        .expect("just waited for");
    cx.update_window(c.window, |_, window, cx| {
        c.ws.update(cx, |w, cx| w.request_close_active_tab(window, cx));
    })
    .unwrap();
    c.sidebar
        .update(cx, |_, cx| cx.emit(SidebarEvent::EditRoutine(rule)));
    cx.run_until_parked();
    let tab = editor(cx, &c);
    wait_for(cx, "the definition", |cx| {
        tab.read_with(cx, |t, cx| t.text_for_test(cx).is_some())
    });
    let text = tab
        .read_with(cx, |t, cx| t.text_for_test(cx))
        .expect("just waited for");
    compile(cx, &tab, &text);
    assert_eq!(tab.read_with(cx, |t, _| t.error_for_test()), None, "{text}");
    assert!(run_sql(
        cx,
        &session,
        "DROP TABLE phase14_ui_r.phase14_ui_rt"
    ));
}

#[gpui_kit::test]
fn a_sqlite_trigger_is_replaced_and_production_asks_first(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase14_routine.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let mut profile = ConnectionProfile::sqlite("phase14", settings);
    profile.color = EnvTag::Prod;
    let c = connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in [
        "CREATE TABLE phase14_t (id INTEGER PRIMARY KEY, n INTEGER)",
        "CREATE TABLE phase14_log (n INTEGER)",
    ] {
        assert!(run_sql(cx, &session, sql), "{sql}");
    }
    let trigger = |value: i32| {
        format!(
            "CREATE TRIGGER main.phase14_tr AFTER INSERT ON phase14_t\nBEGIN\n    \
             INSERT INTO phase14_log VALUES ({value});\nEND"
        )
    };
    start(cx, &c, "main", ObjectKind::Trigger, "phase14_t");
    let tab = editor(cx, &c);
    tab.update(cx, |t, cx| t.set_text_for_test(&trigger(1), cx));
    assert!(!tab.read_with(cx, |t, cx| t.can_compile_for_test(cx)));
    for value in [1, 2] {
        tab.update(cx, |t, _| t.confirm_for_test());
        compile(cx, &tab, &trigger(value));
        assert_eq!(tab.read_with(cx, |t, _| t.error_for_test()), None);
        wait_for(cx, "the version", |cx| {
            tab.read_with(cx, |t, _| t.versions_for_test() == value as usize)
        });
    }
    // A compile that fails after the drop leaves the old trigger.
    tab.update(cx, |t, _| t.confirm_for_test());
    compile(cx, &tab, &trigger(3).replace("VALUES", "VALUES VALUES"));
    assert!(tab.read_with(cx, |t, _| t.error_for_test()).is_some());
    assert!(run_sql(cx, &session, "INSERT INTO phase14_t VALUES (1, 0)"));
    // The check refuses the row unless the second definition is the one that fired, once.
    assert!(run_sql(
        cx,
        &session,
        "CREATE TABLE phase14_only (seen CHECK (seen = '2'))"
    ));
    assert!(run_sql(
        cx,
        &session,
        "INSERT INTO phase14_only SELECT group_concat(n) FROM phase14_log"
    ));
}

#[gpui_kit::test]
fn an_unresolved_variable_in_a_body_is_flagged_at_its_place_for_both_quoting_styles(
    cx: &mut TestAppContext,
) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    start(cx, &c, "public", ObjectKind::Function, "unused");
    let tab = editor(cx, &c);
    for (text, wanted) in [
        (function("RETURN x + missing;"), "missing"),
        (
            "CREATE OR REPLACE FUNCTION f(x integer) RETURNS integer LANGUAGE plpgsql AS 'BEGIN RETURN x + ''a''::int + nope; END'".to_owned(),
            "nope",
        ),
    ] {
        tab.update(cx, |t, cx| t.set_text_for_test(&text, cx));
        cx.run_until_parked();
        let found = tab.read_with(cx, |t, _| t.plpgsql_findings_for_test());
        let hit = found.iter().find(|f| f.0 == "plpgsql-unresolved").unwrap_or_else(|| panic!("no finding for {text}: {found:?}"));
        assert_eq!(&text[hit.1.clone()], wanted, "{text}");
    }
    tab.update(cx, |t, cx| t.set_text_for_test(&function("RETURN x;"), cx));
    cx.run_until_parked();
    assert!(
        tab.read_with(cx, |t, _| t.plpgsql_findings_for_test())
            .is_empty()
    );
}

#[gpui_kit::test]
fn the_source_of_a_function_has_an_edit_button_that_opens_the_editor(cx: &mut TestAppContext) {
    let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_PG_URL") else {
        eprintln!("SKIP: SAVESLOT_TEST_PG_URL not set");
        return;
    };
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    // A refresh asked for during the first load of the objects is dropped: let that finish.
    wait_for(cx, "the first load", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&database)
                .is_some_and(|m| m.model.is_some() && m.progress.is_none())
        })
    });
    for sql in [
        "CREATE SCHEMA IF NOT EXISTS phase18_src",
        "DROP TABLE IF EXISTS phase18_src.t",
        "CREATE TABLE phase18_src.t (id int)",
        "CREATE OR REPLACE FUNCTION phase18_src.phase18_fn() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        assert!(run_sql(cx, &session, sql), "{sql}");
    }
    c.conns
        .update(cx, |p, cx| p.ddl_executed(&database, None, cx));
    let object = |cx: &mut TestAppContext, name: &str, kind: ObjectKind| {
        wait_for(cx, "the object model", |cx| {
            c.conns.read_with(cx, |p, _| {
                p.models
                    .get(&database)
                    .and_then(|m| m.model.as_ref())
                    .and_then(|m| m.schema("phase18_src"))
                    .is_some_and(|s| s.objects.iter().any(|o| o.meta.name == name))
            })
        });
        c.conns.read_with(cx, |p, _| {
            let model = p.models[&database].model.clone().unwrap();
            let o = model
                .schema("phase18_src")
                .unwrap()
                .objects
                .iter()
                .find(|o| o.meta.name == name && o.meta.kind == kind)
                .unwrap();
            crate::sidebar::ObjectRef {
                database: database.clone(),
                schema: "phase18_src".into(),
                name: name.into(),
                kind,
                id: o.meta.id.clone(),
            }
        })
    };
    let show = |cx: &mut TestAppContext, o: crate::sidebar::ObjectRef| {
        c.sidebar
            .update(cx, |_, cx| cx.emit(SidebarEvent::ShowSource(o)));
        wait_for(cx, "the source", |cx| {
            c.ws.read_with(cx, |w, cx| {
                matches!(
                    w.tabs.last().map(|t| &t.view),
                    Some(TabView::Source(v)) if v.read(cx).text_for_test().is_some()
                )
            })
        });
    };
    let drawn =
        |cx: &mut TestAppContext| crate::ddl_folder_ui_tests::drawn(cx, c.window, &["source-edit"]);

    // A table has no editor of its own, so no button.
    let table = object(cx, "t", ObjectKind::Table);
    show(cx, table);
    assert!(drawn(cx).is_empty());

    let function = object(cx, "phase18_fn", ObjectKind::Function);
    show(cx, function);
    crate::ddl_folder_ui_tests::click(cx, c.window, "source-edit", gpui_kit::MouseButton::Left);
    let tab = editor(cx, &c);
    wait_for(cx, "the definition", |cx| {
        tab.read_with(cx, |t, _| !t.is_running_for_test())
    });
    assert!(c.ws.read_with(cx, |w, _| {
        matches!(w.tabs.last().map(|t| &t.view), Some(TabView::Routine(_)))
    }));
    assert!(run_sql(cx, &session, "DROP SCHEMA phase18_src CASCADE"));
}
