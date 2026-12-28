//! *Record run…* and its tab (Phase 17l, ADR-106), on a PostgreSQL server. Each test has a schema
//! of its own, `phase17l_…`, dropped at its start and end.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::test_support::{snapshots, texts};
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    App, AppContext as _, ElementId, Entity, Focusable as _, Subscription, TestAppContext, Window,
};
use saveslot_core::recording::{
    Call, Frame, Moment, OwnMessage, RecordedRoutine, Recording, RunEnd, Step, StepKind, Value,
};
use saveslot_core::{Capabilities, ConnectionProfile, EnvTag, SqliteOpenMode, SqliteSettings};
use saveslot_model::ObjectKind;
use saveslot_pg::record::RecordRequest;

use crate::actions::RecordRun;
use crate::main_window::TabView;
use crate::notify::said_for_test;
use crate::record_dialog::{Filled, RecordDialog, RecordEvent, RecordStart};
use crate::recording_tab::{Origin, RecordingTab};
use crate::routine_tab::RoutineTab;
use crate::sidebar::SidebarEvent;
use crate::table_dialog_ui_tests::run_sql;
use crate::ui_tests::{Connected, connect_main_window, connect_profile, profile_from, wait_for};

const PG: &str = "SAVESLOT_TEST_PG_URL";

pub(crate) struct Case {
    pub(crate) c: Connected,
    schema: String,
}

type Started = Rc<RefCell<Option<(RecordRequest, Filled)>>>;

impl Case {
    /// `None` without the test server.
    pub(crate) fn new(cx: &mut TestAppContext, name: &str) -> Option<Self> {
        Self::with(cx, name, |_| {}, |_| {})
    }

    fn with(
        cx: &mut TestAppContext,
        name: &str,
        profile: impl FnOnce(&mut ConnectionProfile),
        settings: impl FnOnce(&mut saveslot_store::UserSettings),
    ) -> Option<Self> {
        let Some((mut p, pw)) = profile_from(PG) else {
            eprintln!("SKIP: {PG} not set");
            return None;
        };
        profile(&mut p);
        let read_only = p.read_only;
        let c = connect_profile(cx, p, pw, settings);
        let case = Self {
            c,
            schema: format!("phase17l_ui_{name}"),
        };
        if !read_only {
            case.drop_schema(cx);
            case.sql(cx, "CREATE SCHEMA {s}");
        }
        Some(case)
    }

    fn text(&self, sql: &str) -> String {
        sql.replace("{s}", &self.schema)
    }

    #[track_caller]
    pub(crate) fn sql(&self, cx: &mut TestAppContext, sql: &str) {
        let session = self.c.conns.read_with(cx, |p, _| p.session.clone());
        let sql = self.text(sql);
        assert!(run_sql(cx, &session, &sql), "{sql}");
    }

    pub(crate) fn drop_schema(&self, cx: &mut TestAppContext) {
        self.sql(cx, "DROP SCHEMA IF EXISTS {s} CASCADE");
    }

    /// A new routine's editor with `text`.
    fn edit(&self, cx: &mut TestAppContext, text: &str) -> Entity<RoutineTab> {
        let tab = new_routine(cx, &self.c, &self.schema);
        let text = self.text(text);
        tab.update(cx, |t, cx| t.set_text_for_test(&text, cx));
        cx.run_until_parked();
        tab
    }

    fn compile(&self, cx: &mut TestAppContext, tab: &Entity<RoutineTab>) {
        tab.update(cx, |t, cx| t.compile(cx));
        wait_for(cx, "the call", |cx| {
            tab.read_with(cx, |t, _| {
                assert_eq!(t.error_for_test(), None);
                !t.is_running_for_test() && t.call_for_test().is_some()
            })
        });
    }

    /// The dialog of `text`, once its list is read.
    fn dialog(&self, cx: &mut TestAppContext, text: &str) -> Entity<RecordDialog> {
        self.edit(cx, text);
        self.click(cx, "routine-record");
        let dialog = self.open_dialog(cx).expect("the dialog");
        wait_for(cx, "the list", |cx| {
            !dialog.read_with(cx, |d, _| d.reads_for_test())
        });
        dialog
    }

    fn open_dialog(&self, cx: &mut TestAppContext) -> Option<Entity<RecordDialog>> {
        let open = self.with_window(cx, |w, cx| w.has_active_dialog(cx));
        let dialog = self.c.ws.read_with(cx, |w, _| w.record_dialog.clone());
        dialog.filter(|_| open)?.upgrade()
    }

    /// What the dialog starts, once it does.
    fn watch(&self, cx: &mut TestAppContext, d: &Entity<RecordDialog>) -> (Started, Subscription) {
        let started = Started::default();
        let seen = started.clone();
        let sub = cx.update(|cx| {
            cx.subscribe(d, move |_, ev: &RecordEvent, _| {
                let RecordEvent::Start(ready) = ev;
                *seen.borrow_mut() = Some((**ready).clone());
            })
        });
        (started, sub)
    }

    fn with_window<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let window = self.c.window;
        let result = cx.update_window(window, |_, w, cx| f(w, cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        result
    }

    #[track_caller]
    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        self.with_window(cx, |w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
        });
    }

    pub(crate) fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.with_window(cx, |w, cx| w.press(key, cx));
    }

    fn shown(&self, cx: &mut TestAppContext) -> Vec<String> {
        crate::ui_tests::assert_labels_have_their_own_ids(cx);
        self.with_window(cx, |w, cx| {
            w.render_frame(cx);
            let texts: Vec<String> = texts(w).iter().map(|t| t.text().to_owned()).collect();
            let labels = snapshots(w)
                .into_iter()
                .flat_map(|e| {
                    [e.label(), e.description(), e.value()].map(|said| said.map(str::to_owned))
                })
                .flatten();
            texts.into_iter().chain(labels).collect()
        })
    }

    #[track_caller]
    fn sees(&self, cx: &mut TestAppContext, text: &str) {
        let (text, shown) = (self.text(text), self.shown(cx));
        assert!(
            shown.iter().any(|t| t.contains(&text)),
            "{text:?} in {shown:#?}"
        );
    }

    #[track_caller]
    fn sees_not(&self, cx: &mut TestAppContext, text: &str) {
        let (text, shown) = (self.text(text), self.shown(cx));
        assert!(
            !shown.iter().any(|t| t.contains(&text)),
            "{text:?} in {shown:#?}"
        );
    }
}

fn new_routine(cx: &mut TestAppContext, c: &Connected, schema: &str) -> Entity<RoutineTab> {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let schema = schema.to_owned();
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::NewRoutine {
            database,
            schema,
            kind: ObjectKind::Function,
            table: None,
        });
    });
    cx.run_until_parked();
    c.ws.read_with(cx, |w, _| {
        let tab = w.tabs.last().expect("a tab");
        match &tab.view {
            TabView::Routine(v) => v.clone(),
            _ => panic!("not a routine: {}", tab.title),
        }
    })
}

fn set_statement(cx: &mut TestAppContext, case: &Case, d: &Entity<RecordDialog>, sql: &str) {
    let sql = case.text(sql);
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| d.set_statement_for_test(&sql, w, cx));
    });
}

fn can_record(cx: &mut TestAppContext, d: &Entity<RecordDialog>) -> bool {
    d.read_with(cx, |d, cx| d.can_record_for_test(cx))
}

const ADD: &str = "CREATE FUNCTION {s}.add(a integer, b integer) RETURNS integer
LANGUAGE plpgsql AS $$
BEGIN
    RETURN a + b;
END $$";

// ---- the dialog --------------------------------------------------------------------------------

#[gpui_kit::test]
fn it_asks_for_the_parameters(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "asks") else {
        return;
    };
    let tab = case.edit(cx, ADD);
    case.compile(cx, &tab);
    case.click(cx, "routine-record");
    let d = case.open_dialog(cx).expect("the dialog");
    wait_for(cx, "the list", |cx| {
        !d.read_with(cx, |d, _| d.reads_for_test())
    });
    case.sees(cx, "Record a run of add");
    case.sees(cx, "Everything the run does in the database is undone.");
    let names = d.read_with(cx, |d, _| d.fields_for_test());
    assert_eq!(names, ["a", "b"]);
    let (started, _sub) = case.watch(cx, &d);
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| d.set_value_for_test("a", "2", w, cx));
        d.update(cx, |d, cx| d.set_value_for_test("b", "3", w, cx));
    });
    case.click(cx, "record-go");
    assert!(case.open_dialog(cx).is_none());
    let (request, filled) = started.borrow_mut().take().expect("it started");
    assert_eq!(request.binds.values.len(), 2);
    assert_eq!(request.copies.len(), 1);
    assert!(request.statement.contains("$1"), "{}", request.statement);
    assert_eq!(filled.values["b"].as_deref(), Some("3"));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn changing_the_statement_changes_the_fields_and_keeps_values(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "fields") else {
        return;
    };
    let d = case.dialog(cx, ADD);
    let fields = |cx: &mut TestAppContext| d.read_with(cx, |d, _| d.fields_for_test());
    let value = |cx: &mut TestAppContext| d.read_with(cx, |d, cx| d.value_for_test("a", cx));
    assert_eq!(fields(cx), [""; 0]);
    set_statement(cx, &case, &d, "SELECT {s}.add(:a, :b)");
    assert_eq!(fields(cx), ["a", "b"]);
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| d.set_value_for_test("a", "7", w, cx));
    });
    set_statement(cx, &case, &d, "SELECT {s}.add(:c, :a)");
    assert_eq!(fields(cx), ["c", "a"]);
    assert_eq!(value(cx).as_deref(), Some("7"));
    // Also when it was gone in between.
    set_statement(cx, &case, &d, "SELECT 1");
    set_statement(cx, &case, &d, "SELECT {s}.add(:a, 1)");
    assert_eq!(value(cx).as_deref(), Some("7"));
    // What is pasted into the text has no place here.
    set_statement(cx, &case, &d, "SELECT {s}.add(${a}, 1)");
    case.sees(cx, "Write the value into the statement instead.");
    assert!(!can_record(cx, &d));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_secret_is_not_shown(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "secret") else {
        return;
    };
    let d = case.dialog(cx, ADD);
    set_statement(cx, &case, &d, "SELECT :password, :a");
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| {
            d.set_value_for_test("password", "hunter2", w, cx)
        });
        d.update(cx, |d, cx| d.set_value_for_test("a", "plain text", w, cx));
    });
    case.sees(cx, "plain text");
    case.sees_not(cx, "hunter2");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn it_lists_what_the_routine_reaches(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "list") else {
        return;
    };
    case.sql(cx, ADD);
    case.sql(
        cx,
        "CREATE PROCEDURE {s}.ends() LANGUAGE plpgsql AS $$\nBEGIN\n    COMMIT;\nEND $$",
    );
    let d = case.dialog(
        cx,
        "CREATE FUNCTION {s}.top() RETURNS integer LANGUAGE plpgsql AS $$
BEGIN
    CALL {s}.ends();
    RETURN {s}.add(1, 2);
END $$",
    );
    case.sees(cx, "{s}.top");
    case.sees(cx, "{s}.add(integer, integer)");
    case.sees(cx, "Line 5 ends the transaction, so it cannot be recorded.");
    set_statement(cx, &case, &d, "SELECT {s}.top()");
    let (started, _sub) = case.watch(cx, &d);
    // Without `add`: it is the second line, after the routine itself.
    case.click(cx, ("record-routine", 1_usize));
    case.click(cx, "record-go");
    let (request, filled) = started.borrow_mut().take().expect("it started");
    let names: Vec<_> = request
        .copies
        .iter()
        .map(|c| c.routine.name.as_str())
        .collect();
    assert_eq!(names, ["top"]);
    assert_eq!(filled.unticked.len(), 1);
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn text_that_is_not_compiled_is_recorded(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "text") else {
        return;
    };
    case.sql(cx, ADD);
    // Written without OR REPLACE, as one types it.
    let d = case.dialog(cx, &ADD.replace("a + b", "a - b"));
    set_statement(cx, &case, &d, "SELECT {s}.add(5, 3)");
    let (started, _sub) = case.watch(cx, &d);
    case.click(cx, "record-go");
    let (request, _) = started.borrow_mut().take().expect("it started");
    let copy = &request.copies[0];
    assert!(
        copy.sql.contains("CREATE OR REPLACE FUNCTION"),
        "{}",
        copy.sql
    );
    assert!(copy.routine.text.contains("a - b"));
    // The server still has the old one.
    case.sql(cx, "SELECT 1 / ({s}.add(5, 3) - 7)");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_new_text_of_a_recursive_routine_is_what_runs(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "recursive") else {
        return;
    };
    let fact = "CREATE OR REPLACE FUNCTION {s}.fact(n int) RETURNS int LANGUAGE plpgsql AS $$
BEGIN
    IF n < 2 THEN RETURN 1; END IF;
    RETURN n * {s}.fact(n - 1);
END $$";
    case.sql(cx, fact);
    let d = case.dialog(cx, &fact.replace("RETURN 1;", "RETURN 100;"));
    set_statement(cx, &case, &d, "SELECT {s}.fact(3)");
    let (started, _sub) = case.watch(cx, &d);
    case.click(cx, "record-go");
    let (request, _) = started.borrow_mut().take().expect("it started");
    // The server's version says which routine it is, so the run can leave it out.
    let oids: Vec<bool> = request.copies.iter().map(|c| c.oid.is_some()).collect();
    assert_eq!(oids, [false, true]);
    assert!(request.copies[0].routine.text.contains("RETURN 100;"));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_trigger_function_starts_empty(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "trigger") else {
        return;
    };
    let d = case.dialog(
        cx,
        "CREATE FUNCTION {s}.stamp() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RETURN NEW;
END $$",
    );
    assert_eq!(d.read_with(cx, |d, cx| d.statement_for_test(cx)), "");
    case.sees(cx, "Write the statement that calls or fires it.");
    assert!(!can_record(cx, &d));
    set_statement(cx, &case, &d, "INSERT INTO {s}.t VALUES (1)");
    assert!(can_record(cx, &d));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_transaction_command_is_refused_at_once(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "refused") else {
        return;
    };
    let d = case.dialog(cx, ADD);
    for (sql, why) in [
        ("COMMIT", "Transaction commands cannot be recorded"),
        ("SELECT 1; SELECT 2", "Only one statement can be recorded."),
        ("VACUUM", "it does not run in a transaction"),
    ] {
        set_statement(cx, &case, &d, sql);
        case.sees(cx, why);
        assert!(!can_record(cx, &d), "{sql}");
    }
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn production_always_asks(cx: &mut TestAppContext) {
    let prod = |p: &mut ConnectionProfile| p.color = EnvTag::Prod;
    let allowed = |s: &mut saveslot_store::UserSettings| {
        s.guard.insert("prod-ddl".into(), "allow".into());
    };
    let Some(case) = Case::with(cx, "prod", prod, allowed) else {
        return;
    };
    let d = case.dialog(cx, ADD);
    set_statement(cx, &case, &d, "SELECT {s}.add(1, 2)");
    case.sees(cx, "This is a production connection. The run is undone");
    assert!(!can_record(cx, &d));
    case.click(cx, "record-confirm");
    assert!(can_record(cx, &d));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_guard_rule_that_refuses_turns_it_off(cx: &mut TestAppContext) {
    let refuse = |s: &mut saveslot_store::UserSettings| {
        for env in ["none", "dev", "staging", "prod"] {
            s.guard.insert(format!("{env}-ddl"), "block".into());
        }
    };
    let dev = |p: &mut ConnectionProfile| p.color = EnvTag::Dev;
    let Some(case) = Case::with(cx, "guard", dev, refuse) else {
        return;
    };
    let tab = case.edit(cx, ADD);
    let state = tab.read_with(cx, |t, cx| t.record_state_for_test(cx));
    let why = "Your guard rules do not allow schema changes here.";
    assert_eq!(state, Some(Err(why.to_owned())));
    case.click(cx, "routine-record");
    assert!(case.open_dialog(cx).is_none());
    // The command says why, too.
    dispatch(cx, &case);
    assert!(cx.update(said_for_test).contains(&why.to_owned()));
    case.drop_schema(cx);
}

/// The run is undone, but it empties the table and holds it until then.
#[gpui_kit::test]
fn a_statement_the_guard_rules_refuse_cannot_be_recorded(cx: &mut TestAppContext) {
    let refuse = |s: &mut saveslot_store::UserSettings| {
        s.guard.insert("dev-truncate".into(), "block".into());
    };
    let dev = |p: &mut ConnectionProfile| p.color = EnvTag::Dev;
    let Some(case) = Case::with(cx, "blocked", dev, refuse) else {
        return;
    };
    let d = case.dialog(cx, ADD);
    set_statement(cx, &case, &d, "SELECT {s}.add(1, 2)");
    assert!(can_record(cx, &d));
    set_statement(cx, &case, &d, "TRUNCATE {s}.t");
    assert!(!can_record(cx, &d));
    case.sees(cx, "your guard rules do not allow that here");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn read_only_turns_it_off(cx: &mut TestAppContext) {
    let read_only = |p: &mut ConnectionProfile| p.read_only = true;
    let Some(case) = Case::with(cx, "ro", read_only, |_| {}) else {
        return;
    };
    let tab = case.edit(cx, ADD);
    let state = tab.read_with(cx, |t, cx| t.record_state_for_test(cx));
    assert_eq!(state, Some(Err("This connection is read-only.".into())));
}

#[gpui_kit::test]
fn a_line_that_is_not_understood_turns_it_off(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "line") else {
        return;
    };
    let tab = case.edit(cx, &ADD.replace("RETURN a + b;", "IF a THEN RETURN"));
    let state = tab.read_with(cx, |t, cx| t.record_state_for_test(cx));
    let why = state.expect("PL/pgSQL").expect_err("not understood");
    assert!(
        why.starts_with("Line ") && why.contains("is not understood"),
        "{why}"
    );
    case.drop_schema(cx);
}

fn dispatch(cx: &mut TestAppContext, case: &Case) {
    let ws = case.c.ws.clone();
    case.with_window(cx, |w, cx| {
        let focus = ws.read(cx).focus_handle(cx);
        w.focus(&focus, cx);
        w.render_frame(cx);
        w.dispatch_action(Box::new(RecordRun), cx);
    });
}

#[gpui_kit::test]
fn there_is_no_button_elsewhere(cx: &mut TestAppContext) {
    // A function in SQL has no steps.
    if let Some(case) = Case::new(cx, "elsewhere") {
        let sql = "CREATE FUNCTION {s}.one() RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$";
        let tab = case.edit(cx, sql);
        assert_eq!(tab.read_with(cx, |t, cx| t.record_state_for_test(cx)), None);
        case.sees_not(cx, "Record run");
        dispatch(cx, &case);
        let said = cx.update(said_for_test);
        assert!(
            said.iter()
                .any(|s| s.starts_with("Open a PL/pgSQL function")),
            "{said:?}"
        );
        case.drop_schema(cx);
    }
    if let Some(c) = connect_main_window(cx, "SAVESLOT_TEST_CRDB_URL") {
        let tab = new_routine(cx, &c, "public");
        tab.update(cx, |t, cx| {
            t.set_text_for_test(&ADD.replace("{s}", "public"), cx)
        });
        assert_eq!(tab.read_with(cx, |t, cx| t.record_state_for_test(cx)), None);
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut settings = SqliteSettings::new(dir.path().join("phase17l.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let c = connect_profile(
        cx,
        ConnectionProfile::sqlite("phase17l", settings),
        None,
        |_| {},
    );
    let has = c.conns.read_with(cx, |p, _| {
        p.session
            .info()
            .capabilities
            .contains(Capabilities::ROUTINES)
    });
    assert!(!has);
}

#[gpui_kit::test]
fn it_works_with_the_keyboard(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "keys") else {
        return;
    };
    let tab = case.edit(cx, ADD);
    case.compile(cx, &tab);
    dispatch(cx, &case);
    let d = case.open_dialog(cx).expect("the dialog");
    wait_for(cx, "the list", |cx| {
        !d.read_with(cx, |d, _| d.reads_for_test())
    });
    let (started, _sub) = case.watch(cx, &d);
    // The first value has the focus. Tab goes past its NULL box to the next.
    case.with_window(cx, |w, cx| w.input("4", cx));
    case.press(cx, "tab");
    case.press(cx, "tab");
    case.with_window(cx, |w, cx| w.input("5", cx));
    case.press(cx, "enter");
    let (_, filled) = started.borrow_mut().take().expect("it started");
    let values: Vec<_> = filled.values.values().map(|v| v.as_deref()).collect();
    assert_eq!(values, [Some("4"), Some("5")]);
    // Shift+Tab goes back into the statement, and Tab leaves it. Escape closes the dialog.
    case.with_window(cx, |_, cx| {
        case.c.ws.update(cx, |w, cx| {
            w.active = Some(0);
            cx.notify();
        });
    });
    dispatch(cx, &case);
    let d = case.open_dialog(cx).expect("the dialog again");
    let before = d.read_with(cx, |d, cx| d.statement_for_test(cx));
    case.press(cx, "shift-tab");
    case.press(cx, "tab");
    case.with_window(cx, |w, cx| w.input("6", cx));
    let after = d.read_with(cx, |d, cx| d.statement_for_test(cx));
    assert_eq!(after, before);
    let value = d.read_with(cx, |d, cx| d.value_for_test("a", cx));
    assert_eq!(value.as_deref(), Some("6"));
    case.press(cx, "escape");
    assert!(case.open_dialog(cx).is_none());
    case.drop_schema(cx);
}

// ---- the recording -----------------------------------------------------------------------------

pub(crate) const TWICE: &str = "CREATE FUNCTION {s}.twice(n integer) RETURNS integer
LANGUAGE plpgsql AS $$
BEGIN
    RETURN n * 2;
END $$";

pub(crate) const TOTAL: &str = "CREATE FUNCTION {s}.total(up_to integer) RETURNS integer
LANGUAGE plpgsql AS $$
DECLARE
    r record;
    total integer := 0;
BEGIN
    FOR r IN SELECT i AS id, 'x' || i AS name FROM generate_series(1, up_to) i LOOP
        total := total + {s}.twice(r.id);
    END LOOP;
    RETURN total;
END $$";

fn last_recording(cx: &mut TestAppContext, case: &Case) -> Option<Entity<RecordingTab>> {
    case.c.ws.read_with(cx, |w, _| {
        w.tabs.iter().rev().find_map(|t| match &t.view {
            TabView::Recording(v) => Some(v.clone()),
            _ => None,
        })
    })
}

impl Case {
    /// Starts recording `statement` with the editor's `text`.
    fn start(&self, cx: &mut TestAppContext, text: &str, statement: &str) -> Entity<RecordingTab> {
        let d = self.dialog(cx, text);
        set_statement(cx, self, &d, statement);
        self.click(cx, "record-go");
        last_recording(cx, self).expect("a recording tab")
    }

    /// The finished recording.
    pub(crate) fn record(
        &self,
        cx: &mut TestAppContext,
        text: &str,
        statement: &str,
    ) -> Entity<RecordingTab> {
        let tab = self.start(cx, text, statement);
        self.wait(cx, &tab);
        tab
    }

    fn wait(&self, cx: &mut TestAppContext, tab: &Entity<RecordingTab>) {
        wait_for(cx, "the end of the run", |cx| {
            !tab.read_with(cx, |t, _| t.is_running_for_test())
        });
    }
}

fn place(cx: &mut TestAppContext, tab: &Entity<RecordingTab>) -> (String, u32) {
    let (name, line) = tab.read_with(cx, |t, _| t.place_for_test());
    (name, line.unwrap_or_default())
}

/// A recording of one step, shown without a server.
pub(crate) fn open_made_up(cx: &mut TestAppContext, c: &Connected) -> Entity<RecordingTab> {
    open_made_up_of(cx, c, 1)
}

/// The same with `count` variables, calls and messages.
fn open_made_up_of(cx: &mut TestAppContext, c: &Connected, count: usize) -> Entity<RecordingTab> {
    let text = "CREATE FUNCTION f() ...\nRETURN 1";
    let step = Step {
        range: 24..32,
        line: 2,
        body_line: 1,
        variables: (0..count).map(|i| format!("n{i}")).collect(),
        kind: StepKind::Statement,
    };
    let recording = Recording {
        routines: vec![RecordedRoutine {
            schema: "app".into(),
            name: "f".into(),
            text: text.into(),
            steps: vec![step],
        }],
        calls: (0..count)
            .map(|i| Call {
                routine: 0,
                caller: i.checked_sub(1),
            })
            .collect(),
        moments: vec![Moment {
            call: count - 1,
            step: 0,
            stack: (0..count)
                .rev()
                .map(|call| Frame {
                    call,
                    moment: (call + 1 == count).then_some(0),
                    line: None,
                })
                .collect(),
            values: (0..count)
                .map(|_| Value {
                    text: Some("1".into()),
                    cut: false,
                })
                .collect(),
        }],
        messages: (1..count)
            .map(|i| OwnMessage {
                severity: "NOTICE".into(),
                text: format!("message {i}"),
                after: Some(0),
            })
            .collect(),
        end: RunEnd::Cancelled,
        limit: None,
        error_at: None,
    };
    let origin = Origin {
        start: RecordStart {
            database: "d".into(),
            id: None,
            schema: "app".into(),
            name: "f".into(),
            text: text.into(),
            call: None,
        },
        filled: Filled::default(),
        editor: gpui_kit::WeakEntity::new_invalid(),
    };
    let tab = cx
        .update_window(c.window, |_, w, cx| {
            let conns = c.conns.clone();
            let tab = cx.new(|cx| RecordingTab::of_for_test(origin, recording, conns, w, cx));
            c.ws.update(cx, |ws, cx| {
                ws.show_recording("f (recording)".into(), tab.clone(), w, cx)
            });
            tab
        })
        .unwrap();
    cx.run_until_parked();
    tab
}

fn at(cx: &mut TestAppContext, tab: &Entity<RecordingTab>) -> usize {
    tab.read_with(cx, |t, _| t.at_for_test())
}

fn value(cx: &mut TestAppContext, tab: &Entity<RecordingTab>, name: &str) -> (String, bool) {
    let all = tab.read_with(cx, |t, _| t.variables_for_test());
    let found = all.iter().find(|(n, ..)| n == name);
    let (_, text, changed) = found.unwrap_or_else(|| panic!("no {name} in {all:?}"));
    (text.clone().unwrap_or("NULL".into()), *changed)
}

fn is_on(cx: &mut TestAppContext, case: &Case, button: &'static str) -> bool {
    case.with_window(cx, |w, _| w.find(button).disabled() != Some(true))
}

/// `total(2)`: total 7, total 8, twice 6, total 8, twice 6, total 10.
fn total(cx: &mut TestAppContext, name: &str) -> Option<(Case, Entity<RecordingTab>)> {
    let case = Case::new(cx, name)?;
    case.sql(cx, TWICE);
    let tab = case.record(cx, TOTAL, "SELECT {s}.total(2)");
    Some((case, tab))
}

fn at_total(line: u32) -> (String, u32) {
    ("total".into(), line)
}

fn at_twice() -> (String, u32) {
    // The server writes a definition its own way: the body starts on another line there.
    ("twice".into(), 6)
}

#[gpui_kit::test]
fn it_steps_into_over_and_out(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "steps") else {
        return;
    };
    assert_eq!(place(cx, &tab), at_total(7));
    case.sees(cx, "Step 1 of 6, line 7 of {s}.total");
    case.press(cx, "f7");
    assert_eq!(place(cx, &tab), at_total(8));
    case.press(cx, "f7");
    assert_eq!(place(cx, &tab), at_twice());
    case.press(cx, "shift-f8");
    assert_eq!((at(cx, &tab), place(cx, &tab)), (3, at_total(8)));
    case.press(cx, "f8");
    assert_eq!((at(cx, &tab), place(cx, &tab)), (5, at_total(10)));
    // The buttons do the same.
    case.click(cx, "recording-back");
    case.click(cx, "recording-back");
    assert_eq!(at(cx, &tab), 3);
    case.click(cx, "recording-into");
    assert_eq!(at(cx, &tab), 4);
    case.click(cx, "recording-out");
    assert_eq!(at(cx, &tab), 5);
    case.press(cx, "shift-f7");
    case.press(cx, "shift-f7");
    case.click(cx, "recording-over");
    assert_eq!(at(cx, &tab), 5);
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn back_goes_back(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "back") else {
        return;
    };
    let mut seen = vec![place(cx, &tab)];
    for _ in 0..5 {
        case.press(cx, "f7");
        seen.push(place(cx, &tab));
    }
    for there in seen.iter().rev().skip(1) {
        case.press(cx, "shift-f7");
        assert_eq!(place(cx, &tab), *there);
    }
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn buttons_are_off_at_the_ends(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "ends") else {
        return;
    };
    let forward = ["recording-over", "recording-into", "recording-out"];
    assert!(!is_on(cx, &case, "recording-back"));
    assert!(forward.iter().all(|b| is_on(cx, &case, b)));
    // Without breakpoints there is nothing to go to.
    assert!(!is_on(cx, &case, "recording-next"));
    case.press(cx, "shift-f7");
    assert_eq!(at(cx, &tab), 0);
    for _ in 0..9 {
        case.press(cx, "f7");
    }
    assert_eq!(at(cx, &tab), 5);
    assert!(is_on(cx, &case, "recording-back"));
    assert!(forward.iter().all(|b| !is_on(cx, &case, b)));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_breakpoint_stops_the_replay(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "stops") else {
        return;
    };
    // With the key, on the line of the cursor: into `twice`, set it there, and go back.
    case.press(cx, "f7");
    case.press(cx, "f7");
    case.press(cx, "secondary-f8");
    assert_eq!(tab.read_with(cx, |t, _| t.breakpoints_for_test()), [6]);
    case.press(cx, "shift-f7");
    case.press(cx, "shift-f7");
    assert_eq!(at(cx, &tab), 0);
    // It stops the next ones, and stepping over the call as well.
    case.press(cx, "f9");
    assert_eq!((at(cx, &tab), place(cx, &tab)), (2, at_twice()));
    case.press(cx, "f9");
    assert_eq!(at(cx, &tab), 4);
    case.press(cx, "shift-f9");
    assert_eq!(at(cx, &tab), 2);
    case.press(cx, "shift-f7");
    case.press(cx, "f8");
    assert_eq!((at(cx, &tab), place(cx, &tab)), (2, at_twice()));
    // The key takes it away again.
    case.press(cx, "secondary-f8");
    assert_eq!(tab.read_with(cx, |t, _| t.breakpoints_for_test()), [0; 0]);
    // In the margin, beside a line of the source.
    case.press(cx, "shift-f7");
    let editor = tab
        .read_with(cx, |t, _| t.editor_for_test())
        .expect("a source");
    let margin = |cx: &mut TestAppContext, row: usize| {
        let row = editor
            .read_with(cx, |e, _| e.row_bounds(row))
            .expect("on screen");
        gpui_kit::point(row.left() + gpui_kit::px(12.), row.center().y)
    };
    for lines in [vec![10], vec![]] {
        let place = margin(cx, 9);
        let mut window = gpui_kit::VisualTestContext::from_window(case.c.window, cx);
        window.simulate_click(place, gpui_kit::Modifiers::default());
        assert_eq!(tab.read_with(cx, |t, _| t.breakpoints_for_test()), lines);
    }
    // A line without a statement: the next one that has one.
    let place = margin(cx, 8);
    let mut window = gpui_kit::VisualTestContext::from_window(case.c.window, cx);
    window.simulate_click(place, gpui_kit::Modifiers::default());
    assert_eq!(tab.read_with(cx, |t, _| t.breakpoints_for_test()), [10]);
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn into_shows_the_other_routine(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "other") else {
        return;
    };
    let text = |cx: &mut TestAppContext| {
        let editor = tab
            .read_with(cx, |t, _| t.editor_for_test())
            .expect("a source");
        editor.read_with(cx, |e, _| e.value().to_string())
    };
    assert!(text(cx).contains("RETURN total;"));
    case.press(cx, "f7");
    case.press(cx, "f7");
    assert!(text(cx).contains("RETURN n * 2;"));
    case.sees(cx, "Source of {s}.twice");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_caller_shows_its_variables(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "caller") else {
        return;
    };
    case.press(cx, "f7");
    case.press(cx, "f7");
    assert_eq!(value(cx, &tab, "n").0, "1");
    case.click(cx, ("recording-call", 1_usize));
    assert_eq!((at(cx, &tab), place(cx, &tab)), (2, at_total(8)));
    assert_eq!(value(cx, &tab, "up_to").0, "2");
    case.sees(cx, "Shown: the caller, line 8 of {s}.total");
    // The next step is one of the current call.
    case.press(cx, "f7");
    assert_eq!((at(cx, &tab), place(cx, &tab)), (3, at_total(8)));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_call_that_sets_up_its_variables_says_so(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "declare") else {
        return;
    };
    case.sql(cx, TWICE);
    let tab = case.record(
        cx,
        "CREATE FUNCTION {s}.top() RETURNS integer LANGUAGE plpgsql AS $$
DECLARE
    n integer := {s}.twice(4);
BEGIN
    RETURN n;
END $$",
        "SELECT {s}.top()",
    );
    assert_eq!(place(cx, &tab), at_twice());
    case.sees(cx, "top, line 3");
    case.click(cx, ("recording-call", 1_usize));
    case.sees(cx, "Setting up its variables");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_change_is_marked(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "change") else {
        return;
    };
    assert_eq!(value(cx, &tab, "total"), ("0".into(), false));
    case.sees_not(cx, "changed");
    for _ in 0..3 {
        case.press(cx, "f7");
    }
    assert_eq!(value(cx, &tab, "total"), ("2".into(), true));
    assert_eq!(value(cx, &tab, "up_to"), ("2".into(), false));
    case.sees(cx, "changed");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_record_opens(cx: &mut TestAppContext) {
    let Some((case, _tab)) = total(cx, "record") else {
        return;
    };
    case.press(cx, "f7");
    let shown = |cx: &mut TestAppContext| case.shown(cx).iter().any(|t| t == "x1");
    assert!(!shown(cx));
    let button = case.with_window(cx, |w, _| {
        let all = snapshots(w);
        let found = all
            .iter()
            .find(|e| e.label() == Some("Show the fields of r"));
        found.and_then(|e| e.path().last().cloned())
    });
    case.click(cx, button.expect("a button"));
    assert!(shown(cx));
    // It stays open at the next steps.
    case.press(cx, "f8");
    case.sees(cx, "x2");
    case.sees(cx, "Hide the fields of r");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_long_value_says_it_is_cut(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "cut") else {
        return;
    };
    case.record(
        cx,
        "CREATE FUNCTION {s}.long(x text) RETURNS integer LANGUAGE plpgsql AS $$
BEGIN
    RETURN 1;
END $$",
        "SELECT {s}.long(repeat('ab', 900))",
    );
    case.sees(cx, "cut after 1,000 characters");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn an_error_is_at_its_line(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "error") else {
        return;
    };
    let tab = case.record(
        cx,
        "CREATE FUNCTION {s}.bad(n integer) RETURNS integer LANGUAGE plpgsql AS $$
BEGIN
    RAISE NOTICE 'before';
    RETURN 1 / n;
END $$",
        "SELECT {s}.bad(0)",
    );
    case.sees(
        cx,
        "The run failed at line 4 of {s}.bad: division by zero (SQLSTATE 22012)",
    );
    assert_eq!(tab.read_with(cx, |t, _| t.failed_line_for_test()), Some(4));
    // Its own message, which leads to where it was sent.
    case.sees(cx, "NOTICE: before");
    // It is sent by the step that comes next.
    case.sees(cx, "later");
    case.press(cx, "f7");
    assert_eq!(at(cx, &tab), 1);
    case.sees_not(cx, "later");
    case.click(cx, ("recording-message", 0_usize));
    assert_eq!(at(cx, &tab), 0);
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn nothing_reached_says_so(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "nothing") else {
        return;
    };
    let text = TWICE.replace("RETURNS integer", "RETURNS integer STRICT");
    case.record(cx, &text, "SELECT {s}.twice(NULL)");
    case.sees(cx, "The run ended without entering the function.");
    case.drop_schema(cx);
}

const ENDLESS: &str = "CREATE FUNCTION {s}.endless(pause float8) RETURNS integer
LANGUAGE plpgsql AS $$
DECLARE
    n integer := 0;
BEGIN
    LOOP
        n := n + 1;
        PERFORM pg_sleep(pause);
    END LOOP;
END $$";

#[gpui_kit::test]
fn a_limit_says_so(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "limit") else {
        return;
    };
    let tab = case.record(cx, ENDLESS, "SELECT {s}.endless(0)");
    case.sees(cx, "Stopped after 10,000 steps.");
    let recording = tab.read_with(cx, |t, _| t.recording_for_test());
    assert_eq!(recording.expect("a recording").moments.len(), 10_000);
    // The end is as near as the next breakpoint.
    case.press(cx, "secondary-f8");
    case.press(cx, "secondary-f8");
    case.press(cx, "f9");
    assert_eq!(at(cx, &tab), 9_999);
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn cancel_keeps_the_steps(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "cancel") else {
        return;
    };
    let tab = case.start(cx, ENDLESS, "SELECT {s}.endless(0.01)");
    // The count comes from a timer, and the clock of a test stands still by itself.
    wait_for(cx, "some steps", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        tab.read_with(cx, |t, _| t.steps_for_test()) > 5
    });
    case.sees(cx, "steps");
    case.click(cx, "recording-cancel");
    case.wait(cx, &tab);
    case.sees(
        cx,
        "You cancelled the run. These are the steps up to there.",
    );
    let recording = tab.read_with(cx, |t, _| t.recording_for_test());
    assert!(recording.expect("a recording").moments.len() > 5);
    assert_eq!(history(cx)[0].outcome, "cancelled");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_refused_copy_says_so(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "refused_copy") else {
        return;
    };
    let text = TWICE.replace("RETURNS integer", "RETURNS phase17l_no_such_type");
    let tab = case.record(cx, &text, "SELECT {s}.twice(1)");
    case.sees(cx, "Nothing was run");
    let why = tab.read_with(cx, |t, _| t.refusal_for_test().map(str::to_owned));
    let start = case.text("The server refused the copy of {s}.twice: type");
    assert!(
        why.as_ref().is_some_and(|w| w.starts_with(&start)),
        "{why:?}"
    );
    assert!(history(cx).is_empty(), "nothing ran");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn record_again_is_filled_in_and_asks_on_production(cx: &mut TestAppContext) {
    let prod = |p: &mut ConnectionProfile| p.color = EnvTag::Prod;
    let Some(case) = Case::with(cx, "again", prod, |_| {}) else {
        return;
    };
    case.sql(cx, TWICE);
    let d = case.dialog(cx, TOTAL);
    set_statement(cx, &case, &d, "SELECT {s}.total(:n)");
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| d.set_value_for_test("n", "2", w, cx));
    });
    case.click(cx, ("record-routine", 1_usize));
    case.click(cx, "record-confirm");
    case.click(cx, "record-go");
    let tab = last_recording(cx, &case).expect("a recording");
    case.wait(cx, &tab);
    // `twice` is stepped over.
    let recording = tab
        .read_with(cx, |t, _| t.recording_for_test())
        .expect("one");
    assert_eq!(recording.moments.len(), 4);
    // The editor has changed since.
    let editor = case.c.ws.read_with(cx, |w, _| {
        w.tabs.iter().find_map(|t| match &t.view {
            TabView::Routine(v) => Some(v.clone()),
            _ => None,
        })
    });
    let editor = editor.expect("the editor");
    let newer = case.text(TOTAL).replace("RETURN total;", "RETURN -total;");
    editor.update(cx, |t, cx| t.set_text_for_test(&newer, cx));
    case.click(cx, "recording-again");
    let d = case.open_dialog(cx).expect("the dialog");
    wait_for(cx, "the list", |cx| {
        !d.read_with(cx, |d, _| d.reads_for_test())
    });
    let statement = d.read_with(cx, |d, cx| d.statement_for_test(cx));
    assert_eq!(statement, case.text("SELECT {s}.total(:n)"));
    let n = d.read_with(cx, |d, cx| d.value_for_test("n", cx));
    assert_eq!(n.as_deref(), Some("2"));
    assert!(!can_record(cx, &d), "production asks again");
    case.click(cx, "record-confirm");
    case.click(cx, "record-go");
    let second = last_recording(cx, &case).expect("a recording");
    assert_ne!(second, tab);
    case.wait(cx, &second);
    let titles: Vec<String> = case.c.ws.read_with(cx, |w, _| {
        let recordings = w.tabs.iter();
        let recordings = recordings.filter(|t| matches!(t.view, TabView::Recording(_)));
        recordings.map(|t| t.title.clone()).collect()
    });
    assert_eq!(titles, ["total (recording)", "total (recording 2)"]);
    let recording = second
        .read_with(cx, |t, _| t.recording_for_test())
        .expect("one");
    assert!(recording.routines[0].text.contains("RETURN -total;"));
    assert_eq!(recording.routines.len(), 1);
    case.drop_schema(cx);
}

fn history(cx: &mut TestAppContext) -> Vec<saveslot_store::HistoryEntry> {
    cx.update(|cx| {
        let history = &cx.global::<crate::state::AppState>().history;
        history.search("", None, 20)
    })
}

#[gpui_kit::test]
fn closing_the_tab_ends_the_run(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "close") else {
        return;
    };
    // The run holds a lock that is seen from outside.
    case.sql(cx, "CREATE TABLE {s}.seen (n integer)");
    let text = ENDLESS.replace(
        "    LOOP\n",
        "    INSERT INTO {s}.seen VALUES (1);\n    LOOP\n",
    );
    let tab = case.start(cx, &text, "SELECT {s}.endless(0.01)");
    let held = "SELECT 1 / count(*) FROM pg_locks WHERE relation = '{s}.seen'::regclass \
                AND mode = 'RowExclusiveLock'";
    let session = case.c.conns.read_with(cx, |p, _| p.session.clone());
    let sql = case.text(held);
    wait_for(cx, "the run", |cx| run_sql(cx, &session, &sql));
    let ended = tab.downgrade();
    drop(tab);
    case.with_window(cx, |w, cx| {
        case.c
            .ws
            .update(cx, |ws, cx| ws.request_close_active_tab(w, cx));
    });
    assert!(ended.upgrade().is_none(), "nothing keeps the tab");
    wait_for(cx, "the end of the run", |cx| !run_sql(cx, &session, &sql));
    case.sql(
        cx,
        "SELECT 1 / (count(*) + 1 - 0) FROM {s}.seen HAVING count(*) = 0",
    );
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn history_has_no_values(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "history") else {
        return;
    };
    let d = case.dialog(cx, TWICE);
    set_statement(cx, &case, &d, "SELECT {s}.twice(:n)");
    case.with_window(cx, |w, cx| {
        d.update(cx, |d, cx| d.set_value_for_test("n", "987654", w, cx));
    });
    case.click(cx, "record-go");
    let tab = last_recording(cx, &case).expect("a recording");
    case.wait(cx, &tab);
    // The run's value and its result are there, but not in the history.
    assert_eq!(value(cx, &tab, "n").0, "987654");
    let all = history(cx);
    let sql = case.text("-- recorded, then undone\nSELECT {s}.twice(:n)");
    assert_eq!(all[0].sql, sql);
    assert_eq!((all[0].outcome.as_str(), all[0].rows), ("ok", Some(1)));
    assert!(!format!("{all:?}").contains("987654"));
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn the_result_is_shown_and_copied(cx: &mut TestAppContext) {
    let Some((case, tab)) = total(cx, "result") else {
        return;
    };
    // Without messages the result is in front.
    case.sees(cx, "Sort by total");
    let tab_at = |cx: &mut TestAppContext, name: &'static str| {
        crate::ddl_folder_ui_tests::click(cx, case.c.window, name, gpui_kit::MouseButton::Left);
    };
    tab_at(cx, "recording-messages-tab");
    case.sees(cx, "The run sent no messages.");
    case.sees_not(cx, "Sort by total");
    // The other one with the keyboard.
    case.press(cx, "tab");
    case.press(cx, "enter");
    case.sees(cx, "Sort by total");
    let table = tab
        .read_with(cx, |t, _| t.result_for_test())
        .expect("a table");
    table.update(cx, |t, cx| {
        t.delegate_mut().select_cell(0, 0, false);
        cx.notify();
    });
    case.press(cx, "secondary-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("6"));
    case.drop_schema(cx);
}

#[test]
fn the_marks_beside_the_lines_are_drawn() {
    use gpui_kit::AssetSource as _;
    for path in crate::recording_tab::GUTTER_ICONS {
        let file = crate::assets::Assets.load(path);
        assert!(matches!(file, Ok(Some(_))), "{path}");
    }
}

#[gpui_kit::test]
fn rows_start_at_the_left(cx: &mut TestAppContext) {
    let Some((case, _tab)) = total(cx, "left") else {
        return;
    };
    // The call stack is a few hundred pixels wide, and its text much shorter.
    let mut window = gpui_kit::VisualTestContext::from_window(case.c.window, cx);
    let row = window.debug_bounds("recording-row").expect("a call");
    assert!(row.size.width > gpui_kit::px(200.), "{row:?}");
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn long_lists_scroll_with_the_keyboard(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "scroll") else {
        return;
    };
    let tab = open_made_up_of(cx, &case.c, 60);
    let areas =
        |cx: &mut TestAppContext| case.with_window(cx, |w, cx| tab.read(cx).areas_for_test(w));
    for i in 0..3 {
        let mut presses = 0;
        while !areas(cx)[i].0 {
            presses += 1;
            assert!(presses < 60, "Tab does not reach list {i}");
            case.press(cx, "tab");
        }
        assert_eq!(areas(cx)[i].1, 0., "list {i}");
        case.press(cx, "down");
        let line = areas(cx)[i].1;
        assert!(line > 0., "list {i}");
        case.press(cx, "pagedown");
        assert!(areas(cx)[i].1 > line, "list {i}");
        case.press(cx, "end");
        let (_, at, most) = areas(cx)[i];
        assert!(most > 0. && at == most, "list {i}: {at} of {most}");
        case.press(cx, "pageup");
        assert!(areas(cx)[i].1 < most, "list {i}");
        case.press(cx, "home");
        assert_eq!(areas(cx)[i].1, 0., "list {i}");
        case.press(cx, "up");
        assert_eq!(areas(cx)[i].1, 0., "list {i}");
    }
    case.drop_schema(cx);
}

#[gpui_kit::test]
fn a_command_says_how_many_rows(cx: &mut TestAppContext) {
    let Some(case) = Case::new(cx, "command") else {
        return;
    };
    case.sql(cx, "CREATE TABLE {s}.t (n integer)");
    case.sql(
        cx,
        "CREATE FUNCTION {s}.stamp() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
    );
    case.sql(
        cx,
        "CREATE TRIGGER t BEFORE INSERT ON {s}.t FOR EACH ROW EXECUTE FUNCTION {s}.stamp()",
    );
    let text = "CREATE FUNCTION {s}.stamp() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.n := NEW.n + 1;
    RETURN NEW;
END $$";
    let tab = case.record(cx, text, "INSERT INTO {s}.t VALUES (1), (2)");
    case.sees(cx, "INSERT 0 2, 2 rows");
    let names = tab.read_with(cx, |t, _| t.variables_for_test());
    assert!(names.iter().any(|(n, ..)| n == "NEW"), "{names:?}");
    // Nothing of it stays.
    case.sql(cx, "SELECT 1 / (1 - count(*)) FROM {s}.t");
    case.drop_schema(cx);
}
