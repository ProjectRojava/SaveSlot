//! Statement grammar beyond queries: DML, DDL, transactions, session statements and the dialect
//! statements. Valid statements parse without errors into the expected node kind.

use saveslot_sql::{Dialect, SyntaxKind, parse};

fn kinds(sql: &str, dialect: Dialect) -> Vec<SyntaxKind> {
    let p = parse(sql, dialect);
    assert_eq!(p.syntax().text().to_string(), sql, "lossless: {sql}");
    assert!(p.errors().is_empty(), "{sql}\n  {:?}", p.errors());
    p.syntax().children().map(|n| n.kind()).collect()
}

fn one(sql: &str, dialect: Dialect, want: SyntaxKind) {
    assert_eq!(kinds(sql, dialect), [want], "{sql}");
}

use Dialect::{CockroachDb as Crdb, Postgres as Pg, Sqlite};
use SyntaxKind::*;

#[test]
fn insert_forms() {
    for sql in [
        "insert into t values (1)",
        "insert into t (a, b) values (1, 2), (3, default)",
        "insert into s.t as x (a) values (1)",
        "insert into t default values",
        "insert into t overriding system value values (1)",
        "insert into t (a) select a from u",
        "insert into t (a) (select a from u)",
        "insert into t select * from u where x = 1 returning *",
        "insert into t values (1) returning id, a as b",
        "insert into t values (1) on conflict do nothing",
        "insert into t values (1) on conflict (a) do nothing",
        "insert into t values (1) on conflict (a, lower(b) text_pattern_ops) where a > 0 do update set b = excluded.b, c = 1 where t.c < 2 returning *",
        "insert into t values (1) on conflict on constraint t_pkey do update set a = 1",
        "with x as (select 1) insert into t select * from x",
        "insert into t(a) values (1)",
    ] {
        one(sql, Pg, INSERT_STMT);
    }
}

/// Added in PostgreSQL 19.
#[test]
fn insert_can_return_the_row_that_was_there() {
    for sql in [
        "insert into t values (1) on conflict (id) do select returning *",
        "insert into t values (1) on conflict (id) do select where t.a > 1 returning id",
        "insert into t values (1) on conflict (id) do select for no key update where t.a > 1 returning id",
        "insert into t values (1) on conflict on constraint t_pkey do select for share returning *",
    ] {
        one(sql, Pg, INSERT_STMT);
        assert!(!parse(sql, Crdb).errors().is_empty(), "{sql}");
    }
}

#[test]
fn update_forms() {
    for sql in [
        "update t set a = 1",
        "update only t set a = 1, b = default",
        "update t as x set (a, b) = (1, 2) where x.id = 3",
        "update t set (a, b) = (select 1, 2)",
        "update t set a[1] = 2, b.c = 3",
        "update t set a = u.a from u where t.id = u.id returning t.id",
        "update t set a = 1 where current of c",
        "update t x set a = 1",
        "update t set a = 1 order by id limit 5",
        "with c as (select 1) update t set a = (select * from c)",
    ] {
        one(sql, Pg, UPDATE_STMT);
    }
}

#[test]
fn delete_forms() {
    for sql in [
        "delete from t",
        "delete from only t where a = 1 returning *",
        "delete from t as x using u, v where x.id = u.id",
        "delete from t x where x.a in (select 1)",
        "delete from t where current of c",
        "delete from t order by id limit 10",
        "with d as (select 1) delete from t where a in (select * from d)",
    ] {
        one(sql, Pg, DELETE_STMT);
    }
}

#[test]
fn merge_forms() {
    one(
        "merge into t as x using (select 1 id) s on x.id = s.id \
         when matched and s.id > 1 then update set a = 1 \
         when matched then delete \
         when not matched then insert (id) values (s.id) \
         when not matched by source then do nothing returning *",
        Pg,
        MERGE_STMT,
    );
    one(
        "merge into t using u on true when not matched then insert default values",
        Pg,
        MERGE_STMT,
    );
}

#[test]
fn data_modifying_ctes_have_real_nodes() {
    let p = parse(
        "with d as (delete from t returning *), i as (insert into u select * from d returning id) update v set a = 1",
        Pg,
    );
    assert!(p.errors().is_empty(), "{:?}", p.errors());
    let root = p.syntax();
    let stmt = root.first_child().unwrap();
    assert_eq!(stmt.kind(), UPDATE_STMT);
    let inner: Vec<_> = stmt
        .descendants()
        .filter(|n| matches!(n.kind(), DELETE_STMT | INSERT_STMT))
        .map(|n| n.kind())
        .collect();
    assert_eq!(inner, [DELETE_STMT, INSERT_STMT]);
}

#[test]
fn ddl_statements() {
    for (sql, want) in [
        (
            "create table t (a int primary key, b text not null default 'x', c numeric(10, 2)[], unique (b), constraint ck check (a > 0))",
            CREATE_STMT,
        ),
        (
            "create temp table if not exists s.t (like u including all)",
            CREATE_STMT,
        ),
        (
            "create unlogged table t (a int) with (fillfactor = 70) partition by range (a)",
            CREATE_STMT,
        ),
        ("create table t as select 1", CREATE_STMT),
        (
            "create table t partition of p for values from (1) to (2)",
            CREATE_STMT,
        ),
        ("create view v as select 1", CREATE_STMT),
        (
            "create or replace view v (a, b) with (security_barrier) as select 1, 2",
            CREATE_STMT,
        ),
        (
            "create materialized view m as select 1 with no data",
            CREATE_STMT,
        ),
        (
            "create unique index concurrently if not exists i on only t using btree (a, lower(b)) include (c) where a > 0",
            CREATE_STMT,
        ),
        ("create index on t (a)", CREATE_STMT),
        ("create sequence s increment by 2 start 10", CREATE_STMT),
        ("create schema if not exists s authorization u", CREATE_STMT),
        ("create type mood as enum ('sad', 'ok')", CREATE_STMT),
        ("create domain d as int check (value > 0)", CREATE_STMT),
        (
            "create extension if not exists pgcrypto with schema public",
            CREATE_STMT,
        ),
        (
            "create function f(a int, b text default 'x') returns int language sql as $$ select 1; select 2 $$",
            CREATE_STMT,
        ),
        (
            "create or replace procedure p() language plpgsql as $$ begin null; end $$",
            CREATE_STMT,
        ),
        (
            "create function f(a int) returns int language sql begin atomic select a; select a + 1; end",
            CREATE_STMT,
        ),
        (
            "create trigger tr before insert or update on t for each row execute function f()",
            CREATE_STMT,
        ),
        (
            "create constraint trigger tr after insert on t deferrable execute function f()",
            CREATE_STMT,
        ),
        ("create database d", CREATE_STMT),
        ("create role r login", CREATE_STMT),
        ("create foreign table ft (a int) server s", CREATE_STMT),
        (
            "alter table t add column c int, drop column d, alter column a set not null, rename to u",
            ALTER_STMT,
        ),
        (
            "alter table if exists only s.t add constraint c check (a > 0) not valid",
            ALTER_STMT,
        ),
        ("alter index i rename to j", ALTER_STMT),
        ("alter view v owner to u", ALTER_STMT),
        ("alter function f(int, text) rename to g", ALTER_STMT),
        ("alter trigger tr on t rename to tr2", ALTER_STMT),
        (
            "alter default privileges in schema s grant select on tables to u",
            ALTER_STMT,
        ),
        ("drop table t", DROP_STMT),
        ("drop table if exists a, s.b cascade", DROP_STMT),
        ("drop index concurrently i", DROP_STMT),
        ("drop materialized view m", DROP_STMT),
        ("drop function if exists f(int), g()", DROP_STMT),
        ("drop trigger tr on t", DROP_STMT),
        ("drop owned by u", DROP_STMT),
        ("truncate t", TRUNCATE_STMT),
        (
            "truncate table only a, b * restart identity cascade",
            TRUNCATE_STMT,
        ),
        ("comment on table t is 'x'", COMMENT_STMT),
        ("comment on column s.t.c is null", COMMENT_STMT),
        ("comment on materialized view m is 'x'", COMMENT_STMT),
        ("comment on constraint c on t is 'x'", COMMENT_STMT),
        (
            "grant select, insert on table a, b to u with grant option",
            GRANT_STMT,
        ),
        ("grant select (a, b) on t to u", GRANT_STMT),
        (
            "grant all privileges on all tables in schema s to u",
            GRANT_STMT,
        ),
        ("grant r to u", GRANT_STMT),
        ("revoke all on schema s from u cascade", GRANT_STMT),
    ] {
        one(sql, Pg, want);
    }
}

#[test]
fn transaction_and_session_statements() {
    for (sql, want) in [
        ("begin", TX_STMT),
        (
            "begin transaction isolation level serializable read only",
            TX_STMT,
        ),
        ("start transaction", TX_STMT),
        ("commit", TX_STMT),
        ("commit and chain", TX_STMT),
        ("end", TX_STMT),
        ("rollback", TX_STMT),
        ("rollback work", TX_STMT),
        ("rollback to savepoint a", TX_STMT),
        ("abort", TX_STMT),
        ("savepoint a", TX_STMT),
        ("release savepoint a", TX_STMT),
        ("set search_path = a, b", SET_STMT),
        ("set local statement_timeout to '5s'", SET_STMT),
        ("set session authorization default", SET_STMT),
        ("set time zone 'utc'", SET_STMT),
        ("set transaction isolation level read committed", SET_STMT),
        ("reset all", SET_STMT),
        ("reset search_path", SET_STMT),
        ("show search_path", SHOW_STMT),
        ("show all", SHOW_STMT),
    ] {
        one(sql, Pg, want);
    }
    // `;` inside `BEGIN ATOMIC` stays in its function; a plain BEGIN ends at `;`.
    assert_eq!(
        kinds("begin; select 1; commit", Pg),
        [TX_STMT, SELECT_STMT, TX_STMT]
    );
}

#[test]
fn cockroach_statements() {
    for (sql, want) in [
        ("upsert into t values (1, 2)", INSERT_STMT),
        ("upsert into t (a) select 1 returning a", INSERT_STMT),
        ("show ranges from table t", SHOW_STMT),
        ("show create table t", SHOW_STMT),
        ("show jobs", SHOW_STMT),
        (
            "create table t (a int, b int, index (b) using hash with (bucket_count = 8), inverted index (c), family f (a))",
            CREATE_STMT,
        ),
        (
            "create index i on t (a) using hash with (bucket_count = 4)",
            CREATE_STMT,
        ),
        ("create inverted index i on t (j)", CREATE_STMT),
        ("create table t (a int primary key using hash)", CREATE_STMT),
        (
            "alter table t configure zone using num_replicas = 5",
            ALTER_STMT,
        ),
        (
            "alter database d configure zone using gc.ttlseconds = 600",
            ALTER_STMT,
        ),
        (
            "alter range default configure zone using num_replicas = 3",
            ALTER_STMT,
        ),
        ("alter database d add region \"us-east1\"", ALTER_STMT),
        (
            "create changefeed for table t, u into 'kafka://x' with updated",
            CREATE_STMT,
        ),
        (
            "backup database d into 'nodelocal://1/b' as of system time '-10s'",
            BACKUP_STMT,
        ),
        (
            "restore table t from latest in 'nodelocal://1/b'",
            RESTORE_STMT,
        ),
        ("drop index t@idx cascade", DROP_STMT),
        ("delete from t@idx where a = 1", DELETE_STMT),
        ("set cluster setting kv.rangefeed.enabled = true", SET_STMT),
    ] {
        one(sql, Crdb, want);
    }
}

#[test]
fn sqlite_statements() {
    for (sql, want) in [
        ("pragma foreign_keys = on", PRAGMA_STMT),
        ("pragma main.table_info('t')", PRAGMA_STMT),
        ("pragma journal_mode", PRAGMA_STMT),
        ("attach database 'x.db' as x", ATTACH_STMT),
        ("detach x", ATTACH_STMT),
        ("insert or replace into t values (1)", INSERT_STMT),
        (
            "insert or ignore into t (a) values (1) returning rowid",
            INSERT_STMT,
        ),
        ("replace into t values (1)", INSERT_STMT),
        ("update or fail t set a = 1", UPDATE_STMT),
        ("delete from t where rowid = 3", DELETE_STMT),
        (
            "create table t (id integer primary key autoincrement, a text, b) without rowid",
            CREATE_STMT,
        ),
        ("create table t (a int, b text) strict", CREATE_STMT),
        ("create table t (a, b, primary key (a, b))", CREATE_STMT),
        (
            "create table `my t` ([my col] int, \"c\" text)",
            CREATE_STMT,
        ),
        ("create virtual table v using fts5(a, b)", CREATE_STMT),
        (
            "create trigger tr after insert on t begin update u set a = 1; delete from v; end",
            CREATE_STMT,
        ),
        (
            "create trigger tr before update on t when new.a > 1 begin select case when 1 then 2 end; end",
            CREATE_STMT,
        ),
        ("drop table if exists t", DROP_STMT),
        ("begin immediate", TX_STMT),
        ("begin exclusive transaction", TX_STMT),
        (
            "select iif(a > 1, 'x', 'y'), rowid, oid, _rowid_ from t where a glob 'x*' and b not glob 'y'",
            SELECT_STMT,
        ),
        ("select `a`, [b c] from `t`", SELECT_STMT),
        ("select ?, ?1, :name from t where x = ?2", SELECT_STMT),
    ] {
        one(sql, Sqlite, want);
    }
    assert_eq!(
        kinds(
            "create trigger tr after insert on t begin select 1; select 2; end; select 3",
            Sqlite
        ),
        [CREATE_STMT, SELECT_STMT]
    );
}

#[test]
fn the_dialect_matrix() {
    // The same text means different things per dialect.
    let cases: [(&str, [SyntaxKind; 3]); 4] = [
        (
            "upsert into t values (1)",
            [OPAQUE_STMT, INSERT_STMT, OPAQUE_STMT],
        ),
        (
            "pragma foreign_keys = on",
            [OPAQUE_STMT, OPAQUE_STMT, PRAGMA_STMT],
        ),
        (
            "backup database d into 'x'",
            [OPAQUE_STMT, BACKUP_STMT, OPAQUE_STMT],
        ),
        (
            "attach database 'x' as y",
            [OPAQUE_STMT, OPAQUE_STMT, ATTACH_STMT],
        ),
    ];
    for (sql, [pg, crdb, sqlite]) in cases {
        for (dialect, want) in [(Pg, pg), (Crdb, crdb), (Sqlite, sqlite)] {
            let p = parse(sql, dialect);
            assert_eq!(
                p.syntax().first_child().unwrap().kind(),
                want,
                "{sql} in {dialect:?}"
            );
            assert!(
                p.errors().is_empty(),
                "{sql} in {dialect:?}: {:?}",
                p.errors()
            );
        }
    }
    // `REPLACE` is SQLite's and MySQL's; PostgreSQL and CockroachDB report it.
    let replace = "replace into t values (1)";
    for dialect in [Pg, Crdb] {
        assert!(!parse(replace, dialect).errors().is_empty(), "{dialect:?}");
    }
    let sqlite = parse(replace, Sqlite);
    assert!(sqlite.errors().is_empty());
    assert_eq!(sqlite.syntax().first_child().unwrap().kind(), INSERT_STMT);
    // Quoting: `x` and [x] are identifiers only in SQLite.
    let sqlite = parse("select [a b]", Sqlite);
    assert!(sqlite.errors().is_empty());
    let pg = parse("select [a b]", Pg);
    assert!(!pg.errors().is_empty());
    // `INSERT OR` is SQLite's; `GLOB` too.
    assert!(
        !parse("insert or replace into t values (1)", Pg)
            .errors()
            .is_empty()
    );
    assert!(!parse("select a glob 'x'", Pg).errors().is_empty());
}

#[test]
fn unknown_statements_are_opaque_and_error_free() {
    for sql in [
        "vacuum analyze t",
        "copy t from stdin",
        "explain analyze select 1",
        "listen ch",
        "do $$ begin null; end $$",
        "call p(1)",
        "refresh materialized view m",
        "security label for p on table t is 'x'",
        "lock table t in share mode",
        "discard all",
        "prepare p as select 1",
        "execute p(1)",
        "checkpoint",
    ] {
        one(sql, Pg, OPAQUE_STMT);
    }
}
