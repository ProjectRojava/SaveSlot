use std::collections::BTreeMap;

use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::fixtures::shop;
use crate::*;

fn names(text: &str, d: Dialect) -> Vec<(String, ParamKind, usize)> {
    find_params(text, d, ParamPatterns::defaults(d))
        .into_iter()
        .map(|p| (p.name, p.kind, p.occurrences.len()))
        .collect()
}

fn found(text: &str, d: Dialect) -> Vec<String> {
    names(text, d).into_iter().map(|(n, ..)| n).collect()
}

#[test]
fn extraction_table() {
    use Dialect::*;
    let cases: &[(&str, Dialect, &[&str])] = &[
        ("select * from t where id = :id", Postgres, &["id"]),
        (
            "select * from t where id = :id or parent = :id",
            Postgres,
            &["id"],
        ),
        (
            "select * from t where a = :a and b = :b",
            Postgres,
            &["a", "b"],
        ),
        // Strings, comments, quoted names and dollar bodies hide parameters.
        ("select ':id', \":id\", e':id' from t", Postgres, &[]),
        ("select 1 -- :id\n/* :id ${x} */", Postgres, &[]),
        ("do $$ begin perform :id; end $$", Postgres, &[]),
        // Casts are not parameters, and a cast after one is kept out of the name.
        ("select a::int, :n::int from t", Postgres, &["n"]),
        ("select x[1:2], y[lo:hi] from t", Postgres, &[]),
        // PostgreSQL `?` is the JSON operator by default.
        ("select data ? 'k' from t", Postgres, &[]),
        (
            "select * from t where a = $1 and b = $2 and c = $1",
            Postgres,
            &["$1", "$2"],
        ),
        (
            "select * from t where a = ${tbl_filter}",
            Postgres,
            &["tbl_filter"],
        ),
        // SQLite: every `?` is a marker.
        (
            "select * from t where a = ? and b = ?",
            Sqlite,
            &["?1", "?2"],
        ),
        ("select * from t where a = ?1 and b = ?1", Sqlite, &["?1"]),
        (
            "select [col], `x`, \"y\" from t where a = :a",
            Sqlite,
            &["a"],
        ),
    ];
    for (sql, d, want) in cases {
        assert_eq!(found(sql, *d), *want, "{sql}");
    }
}

#[test]
fn question_mark_on_postgres_is_an_operator_after_an_operand_and_a_marker_otherwise() {
    let d = Dialect::Postgres;
    let on = ParamPatterns {
        question: true,
        ..ParamPatterns::defaults(d)
    };
    let f = |s: &str| {
        find_params(s, d, on)
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(f("select data ? 'k' from t where id = ?"), ["?1"]);
    assert_eq!(f("select * from t limit ? offset ?"), ["?1", "?2"]);
    assert_eq!(f("insert into t values (?, ?)"), ["?1", "?2"]);
    assert!(f("select (data) ? 'k', data->'a' ? 'b'").is_empty());
}

#[test]
fn binding_numbers_each_name_once_and_keeps_every_use() {
    let d = Dialect::Postgres;
    let p = ParamPatterns::defaults(d);
    let sql = "select * from t where a = :a or b = :b or c = :a";
    let params = find_params(sql, d, p);
    let values: BTreeMap<&str, Option<String>> =
        BTreeMap::from([("a", Some("1".to_owned())), ("b", None)]);
    let b = bind(sql, d, p, &params, &|n| values.get(n).cloned()).unwrap();
    assert_eq!(b.sql, "select * from t where a = $1 or b = $2 or c = $1");
    assert_eq!(b.values, [Some("1".to_owned()), None]);
}

#[test]
fn a_value_that_looks_like_sql_stays_a_value() {
    let d = Dialect::Postgres;
    let p = ParamPatterns::defaults(d);
    let sql = "select * from t where id = :id";
    let params = find_params(sql, d, p);
    let evil = "1; DROP TABLE t; --";
    let b = bind(sql, d, p, &params, &|_| Some(Some(evil.to_owned()))).unwrap();
    assert_eq!(b.sql, "select * from t where id = $1");
    assert_eq!(b.values, [Some(evil.to_owned())]);
}

#[test]
fn text_substitution_pastes_the_value_and_refuses_null() {
    let d = Dialect::Postgres;
    let p = ParamPatterns::defaults(d);
    let sql = "select * from ${tbl} where id = :id";
    let params = find_params(sql, d, p);
    let ok = bind(sql, d, p, &params, &|n| {
        Some(Some(
            if n == "tbl" { "public.users" } else { "7" }.to_owned(),
        ))
    })
    .unwrap();
    assert_eq!(ok.sql, "select * from public.users where id = $1");
    assert_eq!(ok.values, [Some("7".to_owned())]);
    let null = bind(sql, d, p, &params, &|n| {
        Some((n != "tbl").then(|| "7".to_owned()))
    });
    assert_eq!(null, Err(ParamError::NullText("${tbl}".into())));
    let missing = bind(sql, d, p, &params, &|_| None);
    assert!(matches!(missing, Err(ParamError::Missing(_))));
}

fn typed(sql: &str, engine: EngineKind) -> Vec<(String, Ty)> {
    let d = crate::sql_dialect(engine);
    let p = ParamPatterns::defaults(d);
    let mut params = find_params(sql, d, p);
    infer_types(
        sql,
        d,
        p,
        &mut params,
        &shop(engine),
        &FileContext::default(),
    );
    params.into_iter().map(|p| (p.name, p.ty)).collect()
}

#[test]
fn types_come_from_the_column_a_parameter_is_compared_with() {
    let e = EngineKind::Postgres;
    let cases: &[(&str, &[(&str, Ty)])] = &[
        ("select * from users where id = :id", &[("id", Ty::Int)]),
        ("select * from users where :id = id", &[("id", Ty::Int)]),
        (
            "select * from users u where u.created_at > :since",
            &[("since", Ty::TimestampTz)],
        ),
        (
            "select * from users where email like :pat",
            &[("pat", Ty::Text)],
        ),
        (
            "select * from orders where total between :lo and :hi",
            &[("lo", Ty::Numeric), ("hi", Ty::Numeric)],
        ),
        (
            "select * from orders where user_id in (:a, :b)",
            &[("a", Ty::Int), ("b", Ty::Int)],
        ),
        (
            "update users set name = :n where id = :id",
            &[("n", Ty::Text), ("id", Ty::Int)],
        ),
        ("select * from users limit :n", &[("n", Ty::Int)]),
        ("select :x::uuid", &[("x", Ty::Uuid)]),
        ("select :x", &[("x", Ty::Unknown)]),
        (
            "select * from nowhere where id = :id",
            &[("id", Ty::Unknown)],
        ),
    ];
    for (sql, want) in cases {
        let got = typed(sql, e);
        let want: Vec<_> = want
            .iter()
            .map(|(n, t)| ((*n).to_owned(), t.clone()))
            .collect();
        assert_eq!(got, want, "{sql}");
    }
}

#[test]
fn inferred_types_become_cast_hints() {
    let d = Dialect::Postgres;
    let p = ParamPatterns::defaults(d);
    let sql = "select * from users where id = :id and name = :n";
    let mut params = find_params(sql, d, p);
    infer_types(
        sql,
        d,
        p,
        &mut params,
        &shop(EngineKind::Postgres),
        &FileContext::default(),
    );
    let b = bind(sql, d, p, &params, &|_| Some(Some("x".into()))).unwrap();
    assert_eq!(b.hints, [Some("bigint".to_owned()), None]);
}

#[test]
fn secret_looking_names_are_recognised() {
    assert!(is_secret_name("db_Password"));
    assert!(is_secret_name("api_key"));
    assert!(!is_secret_name("user_id"));
}

#[test]
fn masking_keeps_every_offset_and_makes_the_script_parse() {
    let d = Dialect::Postgres;
    let p = ParamPatterns::defaults(d);
    let sql = "select é from t where a = :id and b = ${col} -- :x\n and c = 'é:y'";
    let masked = mask_params(sql, d, p);
    assert_eq!(masked.len(), sql.len());
    assert_eq!(
        masked,
        "select é from t where a = 000 and b = ______ -- :x\n and c = 'é:y'"
    );
    assert_eq!(param_ranges(sql, d, p).len(), 2);
    let an = Analysis::new(
        &masked,
        d,
        shop(EngineKind::Postgres),
        FileContext::default(),
    );
    assert!(an.syntax_errors().is_empty());
}
