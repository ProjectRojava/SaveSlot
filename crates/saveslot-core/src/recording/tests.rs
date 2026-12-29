//! A recording put together from messages as PostgreSQL sends them, and the replay's rules over
//! made-up runs whose calls are known.

use proptest::prelude::*;

use super::*;

const MARK: &str = "ab12";

fn step(line: u32, kind: StepKind, variables: &[&str]) -> Step {
    Step {
        range: 0..0,
        line: line + 4,
        body_line: line,
        variables: variables.iter().map(|v| (*v).to_owned()).collect(),
        kind,
    }
}

/// Steps on lines 3, 4, … of the body; the last one is its end.
fn routine(schema: &str, name: &str, steps: u32, variables: &[&str]) -> RecordedRoutine {
    RecordedRoutine {
        schema: schema.into(),
        name: name.into(),
        text: String::new(),
        steps: (0..steps)
            .map(|i| {
                let kind = match i {
                    0 => StepKind::First,
                    i if i + 1 == steps => StepKind::End,
                    _ => StepKind::Statement,
                };
                step(i + 3, kind, variables)
            })
            .collect(),
    }
}

fn argument(schema: &str, shown: &str) -> Argument {
    Argument {
        schema: schema.into(),
        shown: shown.into(),
    }
}

fn int() -> Vec<Argument> {
    vec![argument("pg_catalog", "integer")]
}

fn report(r: &mut Recorder, number: usize, values: &str, context: &str) -> Flow {
    let group = match values {
        "" => String::new(),
        v => format!(", [{v}]"),
    };
    r.message(ServerMessage {
        severity: "INFO".into(),
        message: format!("{MARK} [{number}{group}]"),
        context: Some(context.into()),
    })
}

fn recorder(routines: Vec<RecordedRoutine>) -> Recorder {
    let n = routines.len();
    let mut r = Recorder::new(MARK.into(), routines, Limits::default());
    for i in 0..n {
        r.set_signature(i, int());
    }
    r
}

fn done(r: Recorder) -> Recording {
    r.finish(RunEnd::Finished(StatementOutcome::Command {
        tag: "SELECT".into(),
        rows_affected: 1,
    }))
}

fn error(context: &str) -> RunEnd {
    RunEnd::Failed(DbError {
        sqlstate: "22012".into(),
        severity: "ERROR".into(),
        message: "division by zero".into(),
        detail: None,
        hint: None,
        position: None,
        context: Some(context.into()),
    })
}

/// The call of each moment.
fn calls(r: &Recording) -> Vec<usize> {
    r.moments.iter().map(|m| m.call).collect()
}

fn f_and_g() -> Vec<RecordedRoutine> {
    vec![routine("app", "f", 4, &[]), routine("app", "g", 3, &[])]
}

#[test]
fn a_nested_call_has_its_caller() {
    let mut r = recorder(f_and_g());
    report(
        &mut r,
        0,
        "",
        "PL/pgSQL function f(integer) line 3 at RAISE",
    );
    report(
        &mut r,
        1,
        "",
        "PL/pgSQL function f(integer) line 4 at RAISE",
    );
    let inside = "PL/pgSQL function app.g(integer) line 3 at RAISE\nSQL statement \"SELECT app.g(1)\"\nPL/pgSQL function f(integer) line 4 at PERFORM";
    report(&mut r, 4, "", inside);
    report(
        &mut r,
        2,
        "",
        "PL/pgSQL function f(integer) line 5 at RAISE",
    );
    let r = done(r);
    assert_eq!(calls(&r), [0, 0, 1, 0]);
    assert_eq!(r.calls[1].caller, Some(0));
    let stack = &r.moments[2].stack;
    assert_eq!(stack.len(), 2);
    assert_eq!(
        stack[1],
        Frame {
            call: 0,
            moment: Some(1),
            line: Some(8)
        }
    );
}

#[test]
fn two_calls_in_one_line_are_two() {
    let mut r = recorder(f_and_g());
    let f = "PL/pgSQL function f(integer) line 3 at";
    report(&mut r, 0, "", &format!("{f} RAISE"));
    for line in [3, 4, 3, 4] {
        let context = format!("PL/pgSQL function g(integer) line {line} at RAISE\n{f} RETURN");
        report(&mut r, line as usize + 1, "", &context);
    }
    let r = done(r);
    assert_eq!(calls(&r), [0, 1, 1, 2, 2]);
    assert_eq!(r.calls[2].caller, Some(0));
}

#[test]
fn recursion_is_one_call_each() {
    let mut r = recorder(vec![routine("app", "f", 4, &[])]);
    let at = |line: u32, what: &str| format!("PL/pgSQL function f(integer) line {line} at {what}");
    report(&mut r, 0, "", &at(3, "RAISE"));
    report(
        &mut r,
        0,
        "",
        &[at(3, "RAISE"), at(3, "assignment")].join("\n"),
    );
    report(
        &mut r,
        0,
        "",
        &[at(3, "RAISE"), at(3, "assignment"), at(3, "assignment")].join("\n"),
    );
    report(
        &mut r,
        1,
        "",
        &[at(4, "RAISE"), at(3, "assignment")].join("\n"),
    );
    report(&mut r, 1, "", &at(4, "RAISE"));
    let r = done(r);
    assert_eq!(calls(&r), [0, 1, 2, 1, 0]);
    assert_eq!(r.calls[2].caller, Some(1));
}

#[test]
fn a_caught_error_takes_its_calls_off_the_stack() {
    let mut r = recorder(vec![
        routine("app", "f", 4, &[]),
        routine("app", "g", 3, &[]),
        routine("app", "h", 3, &[]),
    ]);
    let line =
        |f: &str, n: u32, at: &str| format!("PL/pgSQL function {f}(integer) line {n} at {at}");
    report(&mut r, 0, "", &line("f", 3, "RAISE"));
    report(
        &mut r,
        4,
        "",
        &[line("g", 3, "RAISE"), line("f", 3, "PERFORM")].join("\n"),
    );
    report(
        &mut r,
        7,
        "",
        &[
            line("h", 3, "RAISE"),
            line("g", 3, "PERFORM"),
            line("f", 3, "PERFORM"),
        ]
        .join("\n"),
    );
    // `f` handles what `h` raised, and calls `h` itself.
    report(&mut r, 1, "", &line("f", 4, "RAISE"));
    report(
        &mut r,
        7,
        "",
        &[line("h", 3, "RAISE"), line("f", 4, "PERFORM")].join("\n"),
    );
    let r = done(r);
    assert_eq!(calls(&r), [0, 1, 2, 0, 3]);
    assert_eq!(r.calls[3].caller, Some(0));
    assert_eq!(r.moments[4].stack.len(), 2);
}

#[test]
fn a_trigger_is_called_by_the_statement() {
    let mut routines = f_and_g();
    routines[1].name = "tr".into();
    let mut r = recorder(routines);
    r.set_signature(1, Vec::new());
    report(
        &mut r,
        0,
        "",
        "PL/pgSQL function f(integer) line 3 at RAISE",
    );
    let inside = "PL/pgSQL function tr() line 3 at RAISE\nSQL statement \"insert into t\nvalues (1)\"\nPL/pgSQL function f(integer) line 3 at SQL statement";
    report(&mut r, 4, "", inside);
    let r = done(r);
    assert_eq!(r.calls[1].caller, Some(0));
}

#[test]
fn a_routine_that_is_setting_up_its_variables_is_the_caller() {
    let setup = "during statement block local variable initialization";
    let mut r = recorder(f_and_g());
    let g = "PL/pgSQL function g(integer) line 3 at RAISE";
    let f = |n: u32, rest: &str| format!("PL/pgSQL function f(integer) line {n} {rest}");
    // Twice: the second call of `f` is not the first one, which ended.
    for _ in 0..2 {
        report(&mut r, 4, "", &format!("{g}\n{}", f(2, setup)));
        report(&mut r, 0, "", &f(3, "at RAISE"));
    }
    let r = done(r);
    // f is call 0 and 2, g is 1 and 3.
    assert_eq!(calls(&r), [1, 0, 3, 2]);
    let waiting = r.moments[0].stack[1];
    assert_eq!(
        (waiting.call, waiting.moment, waiting.line),
        (0, None, Some(6))
    );
    assert_eq!(r.calls[3].caller, Some(2));
    assert_eq!(r.moments[2].stack[1].moment, None);
}

#[test]
fn a_block_inside_the_body_sets_up_variables_in_the_same_call() {
    let mut routines = f_and_g();
    // Everything on one line, as some people write.
    routines[0].text = "<<b>> DECLARE x int := g(1); BEGIN NULL; END".into();
    for s in &mut routines[0].steps {
        s.body_line = 1;
    }
    routines[0].steps[1].range = 0..44;
    let mut r = recorder(routines);
    report(
        &mut r,
        0,
        "",
        "PL/pgSQL function f(integer) line 1 at RAISE",
    );
    report(
        &mut r,
        1,
        "",
        "PL/pgSQL function f(integer) line 1 at RAISE",
    );
    report(
        &mut r,
        4,
        "",
        "PL/pgSQL function g(integer) line 3 at RAISE\nPL/pgSQL function f(integer) line 1 during statement block local variable initialization",
    );
    let r = done(r);
    assert_eq!(calls(&r), [0, 0, 1]);
    assert_eq!(r.calls[1].caller, Some(0));
}

#[test]
fn signatures_match_with_and_without_schemas() {
    let mut routines = vec![
        routine("app", "f", 3, &[]),
        routine("other", "f", 3, &[]),
        routine("we ird", "F", 3, &[]),
    ];
    routines[2].name = "F".into();
    let mut r = Recorder::new(MARK.into(), routines, Limits::default());
    let kind = |shown: &str| vec![argument("app", shown), argument("pg_catalog", "integer")];
    r.set_signature(0, kind("app.kind[]"));
    r.set_signature(1, kind("kind[]"));
    r.set_signature(2, int());
    let caller = |c: &str| {
        format!(
            "PL/pgSQL function \"we ird\".\"F\"(integer) line 3 at RAISE\nPL/pgSQL function {c} line 3 at PERFORM"
        )
    };
    let of = |r: &Recorder, m: usize| r.moments[m].stack.get(1).map(|f| r.calls[f.call].routine);
    report(&mut r, 6, "", &caller("app.f(app.kind[],integer)"));
    report(&mut r, 6, "", &caller("other.f(kind[],integer)"));
    report(&mut r, 6, "", &caller("f(kind[],integer)"));
    // The one without a schema is the one that was open there.
    assert_eq!(
        (of(&r, 0), of(&r, 1), of(&r, 2)),
        (Some(0), Some(1), Some(1))
    );
    // Another name that ends the same, another type, another number of arguments.
    for other in [
        "my_f(kind[],integer)",
        "x.f(kind[],integer)",
        "f(kind,integer)",
        "f(kind[])",
    ] {
        report(&mut r, 6, "", &caller(other));
        assert_eq!(of(&r, r.moments.len() - 1), None, "{other}");
    }
    // Nothing is open and two fit: no guess.
    report(&mut r, 6, "", &caller("f(kind[],integer)"));
    assert_eq!(of(&r, r.moments.len() - 1), None);
}

#[test]
fn translated_messages_work() {
    for (own, caller, setup) in [
        (
            "PL/pgSQL-Funktion g(integer) Zeile 3 bei RAISE",
            "PL/pgSQL-Funktion f(integer) Zeile 4 bei PERFORM",
            "PL/pgSQL-Funktion f(integer) Zeile 2 bei Initialisierung lokaler Variablen",
        ),
        (
            "fonction PL/pgSQL g(integer), ligne 3 à RAISE",
            "fonction PL/pgSQL f(integer), ligne 4 à PERFORM",
            "fonction PL/pgSQL f(integer), ligne 2 lors de l'initialisation",
        ),
        (
            "PL/pgSQL関数g(integer)の3行目 - RAISE",
            "PL/pgSQL関数f(integer)の4行目 - PERFORM",
            "PL/pgSQL関数f(integer)の2行目 変数の初期化中",
        ),
    ] {
        let mut r = recorder(f_and_g());
        report(&mut r, 4, "", &format!("{own}\n{setup}"));
        report(&mut r, 4, "", &format!("{own}\n{caller}"));
        let r = done(r);
        assert_eq!(r.moments[0].stack[1].line, Some(6), "{own}");
        assert_eq!(r.moments[1].stack[1].line, Some(8), "{own}");
    }
}

#[test]
fn sql_text_in_the_context_is_not_a_caller() {
    let mut r = recorder(f_and_g());
    for quoted in [
        "SQL statement \"select 'f(integer) 3'\"",
        "instruction SQL « select f(integer) 3 »",
        "SQL-Anweisung „select f(integer) 3“",
    ] {
        let context = format!("PL/pgSQL function g(integer) line 3 at RAISE\n{quoted}");
        report(&mut r, 4, "", &context);
    }
    assert!(r.moments.iter().all(|m| m.stack.len() == 1));
}

#[test]
fn sql_over_several_lines_in_the_context_is_not_a_caller() {
    for (own, quoted, caller) in [
        (
            "PL/pgSQL function g(integer) line 3 at RAISE",
            "SQL statement \"SELECT a,\n f(integer) + 2,\n b\"",
            "PL/pgSQL function f(integer) line 4 at SQL statement",
        ),
        (
            "PL/pgSQL関数g(integer)の3行目 - RAISE",
            "SQL文\"SELECT a,\n f(integer) + 2,\n b\"",
            "PL/pgSQL関数f(integer)の4行目 - SQL文",
        ),
    ] {
        let mut r = recorder(f_and_g());
        report(&mut r, 4, "", &format!("{own}\n{quoted}\n{caller}"));
        let r = r.finish(error(&format!("{quoted}\n{caller}")));
        let lines: Vec<_> = r.moments[0].stack.iter().map(|f| f.line).collect();
        assert_eq!(lines, [Some(7), Some(8)], "{own}");
        assert_eq!(r.error_at, Some((0, 8)), "{own}");
        // Before the first report too.
        let r = recorder(f_and_g()).finish(error(&format!("{quoted}\n{caller}")));
        assert_eq!(r.error_at, Some((0, 8)), "{own}");
        let r = recorder(f_and_g()).finish(error(quoted));
        assert_eq!(r.error_at, None, "{own}");
    }
}

#[test]
fn a_message_that_only_looks_like_a_report_is_the_routines_own() {
    let mut r = recorder(vec![routine("app", "f", 3, &["a"])]);
    let own = |r: &mut Recorder, severity: &str, message: &str| {
        r.message(ServerMessage {
            severity: severity.into(),
            message: message.into(),
            context: None,
        })
    };
    own(&mut r, "INFO", "ffff [0, [null]]");
    report(&mut r, 0, "null", "");
    own(&mut r, "INFO", "ab12 [9, [null]]");
    own(&mut r, "INFO", "ab12 [0]");
    own(&mut r, "INFO", "ab12 [0, [7]]");
    own(&mut r, "NOTICE", "ab12 [0, [null]]");
    own(&mut r, "NOTICE", &"é".repeat(MESSAGE_CHARS + 5));
    let r = done(r);
    assert_eq!(r.moments.len(), 1);
    assert_eq!(r.messages.len(), 6);
    assert_eq!(r.messages[0].after, None);
    assert_eq!(r.messages[1].after, Some(0));
    assert_eq!(r.messages[5].text.chars().count(), MESSAGE_CHARS);
}

#[test]
fn null_a_json_null_and_an_empty_text_are_three_things() {
    let mut r = recorder(vec![routine("app", "f", 3, &["a", "b", "c"])]);
    report(&mut r, 0, r#"null, "null", "\"\"""#, "");
    let shown: Vec<_> = r.moments[0].values.iter().map(Value::shown).collect();
    assert_eq!(shown, [None, Some("null".into()), Some(String::new())]);
}

#[test]
fn a_long_value_is_cut_and_says_so() {
    let mut r = recorder(vec![routine("app", "f", 3, &["a", "b"])]);
    let (fits, long) = ("é".repeat(1_000), "é".repeat(1_001));
    report(&mut r, 0, &format!("{fits:?}, {long:?}"), "");
    let values = &r.moments[0].values;
    assert_eq!((values[0].cut, values[1].cut), (false, true));
    assert_eq!(values[1].text.as_deref(), Some(fits.as_str()));
    // A text cut inside an escape reads up to it.
    let cut = Value {
        text: Some(r#""it\u00"#.into()),
        cut: true,
    };
    assert_eq!(cut.shown().as_deref(), Some("it"));
}

#[test]
fn fields_keep_every_digit() {
    let of = |v: &str| fields(v).unwrap_or_default();
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(
        of(r#"{"b":12345678901234567890.123,"a":{"x": [1.10]},"b":null}"#),
        [
            pair("b", "12345678901234567890.123"),
            pair("a", r#"{"x": [1.10]}"#),
            pair("b", "null")
        ]
    );
    assert_eq!(fields(r#"{"a":1,"b":"#), None);
    assert_eq!(fields("[1]"), None);
    assert_eq!(fields("5"), None);
}

#[test]
fn the_limits_stop_it() {
    let mut r = recorder(vec![routine("app", "f", 3, &[])]);
    for _ in 0..10_000 {
        assert_eq!(report(&mut r, 1, "", ""), Flow::Go);
    }
    assert_eq!(report(&mut r, 1, "", ""), Flow::Stop);
    assert_eq!(report(&mut r, 1, "", ""), Flow::Stop);
    let r = r.finish(RunEnd::Cancelled);
    assert_eq!((r.moments.len(), r.limit), (10_000, Some(Limit::Steps)));

    let limits = Limits {
        steps: 10,
        bytes: 100,
    };
    let mut r = Recorder::new(MARK.into(), vec![routine("app", "f", 3, &[])], limits);
    assert_eq!(report(&mut r, 1, "", ""), Flow::Go);
    assert_eq!(report(&mut r, 1, "", &"x".repeat(100)), Flow::Stop);
    let r = r.finish(RunEnd::Cancelled);
    assert_eq!((r.moments.len(), r.limit), (1, Some(Limit::Bytes)));
}

#[test]
fn an_error_is_at_the_innermost_recorded_line() {
    let r = recorder(f_and_g());
    let context = "PL/pgSQL expression \"1/0\"\nPL/pgSQL function other(integer) line 9 at RETURN\nPL/pgSQL function g(integer) line 4 at PERFORM\nPL/pgSQL function f(integer) line 3 at PERFORM";
    assert_eq!(r.finish(error(context)).error_at, Some((1, 8)));
    assert_eq!(recorder(f_and_g()).finish(error("x")).error_at, None);
}

#[test]
fn a_breakpoint_moves_to_the_next_statement() {
    let r = done(recorder(f_and_g()));
    let mut b = Breakpoints::default();
    assert_eq!(b.toggle(&r, 0, 1), Some(7));
    assert_eq!(b.toggle(&r, 1, 8), Some(8));
    assert_eq!((b.lines(&r, 0), b.lines(&r, 1)), (vec![7], vec![8]));
    assert_eq!(b.toggle(&r, 0, 11), None);
    // Beside a line without a statement it only ever sets one.
    assert_eq!(b.toggle(&r, 0, 1), Some(7));
    assert_eq!(b.lines(&r, 0), [7]);
    assert_eq!(b.toggle(&r, 0, 7), Some(7));
    assert!(b.lines(&r, 0).is_empty());
}

#[test]
fn one_line_stops_once() {
    let mut f = routine("app", "f", 4, &[]);
    f.steps[1].line = 7;
    let mut r = recorder(vec![f]);
    for step in [0, 1, 2, 3] {
        report(&mut r, step, "", "");
    }
    let r = done(r);
    let mut b = Breakpoints::default();
    b.toggle(&r, 0, 7);
    assert_eq!(r.previous_breakpoint(3, &b), Some(0));
    assert_eq!(r.next_breakpoint(0, &b), Some(3));
}

#[test]
fn only_changes_in_the_same_call_are_marked() {
    let mut r = recorder(vec![routine("app", "f", 4, &["a", "b"])]);
    let own = "PL/pgSQL function f(integer) line 3 at RAISE";
    report(&mut r, 0, r#""1", "1""#, own);
    report(&mut r, 1, r#""2", "1""#, own);
    // Another call with other values.
    report(&mut r, 0, r#""5", "5""#, own);
    report(&mut r, 1, r#""5", null"#, own);
    let r = done(r);
    let changed: Vec<_> = (0..4).map(|i| r.changed(i)).collect();
    assert_eq!(
        changed,
        [
            vec![false, false],
            vec![true, false],
            vec![false, false],
            vec![false, true]
        ]
    );
}

/// What a call does: a step of its own, or a call of a routine in the middle of one.
#[derive(Debug, Clone)]
enum Act {
    Step,
    Call(usize, Vec<Act>),
}

fn acts() -> impl Strategy<Value = Vec<Act>> {
    let leaf = prop::collection::vec(Just(Act::Step), 0..3);
    leaf.prop_recursive(4, 30, 4, |inner| {
        prop::collection::vec(
            prop_oneof![
                Just(Act::Step),
                (0..3usize, inner).prop_map(|(r, a)| Act::Call(r, a))
            ],
            0..4,
        )
    })
}

/// Sends what the server would for a call of `routine`, and notes which call each report is of.
fn run(
    r: &mut Recorder,
    truth: &mut Vec<usize>,
    next: &mut usize,
    routine: usize,
    acts: &[Act],
    outer: &str,
) {
    let call = *next;
    *next += 1;
    let send = |r: &mut Recorder, truth: &mut Vec<usize>, step: usize| {
        let context = format!(
            "PL/pgSQL function r{routine}(integer) line {} at RAISE\n{outer}",
            step + 3
        );
        report(r, routine * 3 + step, "", &context);
        truth.push(call);
    };
    send(r, truth, 0);
    let mut step = 0;
    for act in acts {
        match act {
            Act::Step => {
                step = 1;
                send(r, truth, step);
            }
            Act::Call(other, inner) => {
                let context = format!(
                    "PL/pgSQL function r{routine}(integer) line {} at PERFORM\n{outer}",
                    step + 3
                );
                run(r, truth, next, *other, inner, &context);
            }
        }
    }
}

fn recorded(acts: &[Act]) -> (Recording, Vec<usize>) {
    let routines = (0..3)
        .map(|i| routine("app", &format!("r{i}"), 3, &[]))
        .collect();
    let mut r = recorder(routines);
    let (mut truth, mut next) = (Vec::new(), 0);
    run(&mut r, &mut truth, &mut next, 0, acts, "");
    (done(r), truth)
}

proptest! {
    #[test]
    fn every_report_is_of_the_call_that_made_it(acts in acts()) {
        let (r, truth) = recorded(&acts);
        prop_assert_eq!(calls(&r), truth);
        for m in &r.moments {
            // The stack is the way to the outermost call.
            let mut caller = Some(m.call);
            for f in &m.stack {
                prop_assert_eq!(Some(f.call), caller);
                caller = r.calls[f.call].caller;
            }
            prop_assert_eq!(caller, None);
        }
    }

    #[test]
    fn stepping_keeps_its_rules(acts in acts(), lines in prop::collection::vec((0..3usize, 1..9u32), 0..3)) {
        let (r, _) = recorded(&acts);
        let mut b = Breakpoints::default();
        for (routine, line) in lines {
            b.toggle(&r, routine, line);
        }
        let last = r.moments.len() - 1;
        for at in 0..=last {
            let m = &r.moments[at];
            prop_assert_eq!(r.step_into(at).and_then(|i| r.step_back(i)), (at < last).then_some(at));
            let ways = [r.step_into(at), r.step_over(at, &b), r.step_out(at, &b), r.next_breakpoint(at, &b)];
            for to in ways {
                prop_assert_eq!(to.is_some(), at < last);
                prop_assert!(to.is_none_or(|t| t > at && t <= last));
            }
            prop_assert_eq!(r.previous_breakpoint(at, &b).is_some(), at > 0);
            let open = |skip: usize, to: usize| m.stack.iter().skip(skip).any(|f| f.call == r.moments[to].call);
            if let (Some(over), Some(out)) = (r.step_over(at, &b), r.step_out(at, &b)) {
                prop_assert!(over == last || open(0, over) || r.stops(&r.moments[over], &b));
                prop_assert!(out == last || open(1, out) || r.stops(&r.moments[out], &b));
                prop_assert!(over <= out);
                // Nothing on the way was skipped.
                for between in at + 1..over {
                    prop_assert!(!open(0, between) && !r.stops(&r.moments[between], &b));
                }
            }
        }
    }
}
