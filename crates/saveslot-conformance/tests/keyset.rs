//! Phase 12c: keyset paging (ADR-035) returns exactly the rows of the full order, on every engine.
//!
//! Each walk pages through a table by key, forward from the start and backward from the end, and
//! must reproduce the full `ORDER BY` result: no row skipped, none repeated, NULLs where the engine
//! sorts them. Tables are prefixed `phase12_keyset_` and dropped at the end.

use saveslot_conformance::{Target, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::{
    Dir, KeyColumn, PageRequest, RelationKind, RelationRef, Seek, build_keyset_query, dialect_for,
    key_order, key_sort, key_values,
};
use saveslot_pg::SessionHandle;

fn relation(t: &Target, table: &str) -> RelationRef {
    RelationRef {
        database: t.database().to_owned(),
        schema: t.schema().to_owned(),
        name: table.to_owned(),
        kind: RelationKind::Table,
    }
}

fn request(t: &Target, table: &str, columns: &[&str], limit: u32) -> PageRequest {
    PageRequest {
        computed: Vec::new(),
        table: relation(t, table),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        order: vec![],
        default_order: vec![],
        filter: None,
        value_filters: vec![],
        limit,
        offset: 0,
    }
}

/// Rows as `id` text plus the key values of each row.
struct Page {
    ids: Vec<String>,
    first: Option<Vec<Option<String>>>,
    last: Option<Vec<Option<String>>>,
}

fn fetch(s: &SessionHandle, req: &PageRequest, keys: &[KeyColumn], seek: &Seek) -> Page {
    let meta = block_on(s.table_columns(&req.table.schema, &req.table.name)).expect("columns");
    let (rs, _) = block_on(s.fetch_keyset_page(req, keys, seek, &meta))
        .unwrap_or_else(|e| panic!("keyset page for {seek:?} failed: {e}"));
    let id_at = req
        .columns
        .iter()
        .position(|c| c == "id")
        .expect("id is selected");
    Page {
        ids: rs
            .rows
            .iter()
            .map(|r| r[id_at].as_str().unwrap_or("NULL").to_owned())
            .collect(),
        first: rs
            .rows
            .first()
            .and_then(|r| key_values(keys, &req.columns, r)),
        last: rs
            .rows
            .last()
            .and_then(|r| key_values(keys, &req.columns, r)),
    }
}

/// Every row in the full order (one OFFSET-free query with a large limit).
fn full(s: &SessionHandle, req: &PageRequest, keys: &[KeyColumn]) -> Vec<String> {
    let mut all = req.clone();
    all.order = key_sort(keys);
    all.limit = 100_000;
    let (rs, _) = block_on(s.fetch_page(&all, &[])).expect("full order");
    let id_at = req.columns.iter().position(|c| c == "id").expect("id");
    rs.rows
        .iter()
        .map(|r| r[id_at].as_str().unwrap_or("NULL").to_owned())
        .collect()
}

fn walk_forward(s: &SessionHandle, req: &PageRequest, keys: &[KeyColumn]) -> Vec<String> {
    let mut out = Vec::new();
    let mut first = request_page_zero(s, req, keys);
    loop {
        out.extend(first.ids.clone());
        let Some(last) = first.last.clone() else {
            break;
        };
        first = fetch(s, req, keys, &Seek::After(last));
        if first.ids.is_empty() {
            break;
        }
    }
    out
}

fn request_page_zero(s: &SessionHandle, req: &PageRequest, keys: &[KeyColumn]) -> Page {
    // The first page is an ordinary page in the key order; keyset takes over from its last row.
    let mut zero = req.clone();
    zero.order = key_sort(keys);
    let (rs, _) = block_on(s.fetch_page(&zero, &[])).expect("first page");
    let id_at = req.columns.iter().position(|c| c == "id").expect("id");
    Page {
        ids: rs
            .rows
            .iter()
            .map(|r| r[id_at].as_str().unwrap_or("NULL").to_owned())
            .collect(),
        first: rs
            .rows
            .first()
            .and_then(|r| key_values(keys, &req.columns, r)),
        last: rs
            .rows
            .last()
            .and_then(|r| key_values(keys, &req.columns, r)),
    }
}

fn walk_backward(s: &SessionHandle, req: &PageRequest, keys: &[KeyColumn]) -> Vec<String> {
    let mut pages = Vec::new();
    let mut page = fetch(s, req, keys, &Seek::End);
    loop {
        let first = page.first.clone();
        pages.push(page.ids);
        let Some(first) = first else { break };
        page = fetch(s, req, keys, &Seek::Before(first));
        if page.ids.is_empty() {
            break;
        }
    }
    pages.into_iter().rev().flatten().collect()
}

/// A deterministic spread of values with duplicates and NULLs.
fn grp(i: u32) -> String {
    match i % 7 {
        0 | 3 => "NULL".to_owned(),
        k => format!("'g{}'", (i * 13 + k) % 5),
    }
}

#[test]
fn keyset_walks_reproduce_the_full_order_in_both_directions() {
    const TABLE: &str = "phase12_keyset_walk";
    for t in targets() {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let create = format!("CREATE TABLE {TABLE} (id int PRIMARY KEY, grp text, n int NOT NULL)");
        ok(&t, &exec(&s, &create), &create);
        let values: Vec<String> = (1..=137u32)
            .map(|i| format!("({}, {}, {})", (i * 37) % 1000, grp(i), i % 4))
            .collect();
        let insert = format!("INSERT INTO {TABLE} VALUES {}", values.join(", "));
        ok(&t, &exec(&s, &insert), &insert);
        let meta = block_on(s.table_columns(t.schema(), TABLE)).expect("columns");
        let d = dialect_for(t.engine);
        let orders: Vec<Vec<(String, Dir)>> = vec![
            vec![],
            vec![("id".into(), Dir::Desc)],
            vec![("grp".into(), Dir::Asc)],
            vec![("grp".into(), Dir::Desc)],
            vec![("n".into(), Dir::Desc), ("grp".into(), Dir::Asc)],
            vec![("grp".into(), Dir::Asc), ("n".into(), Dir::Desc)],
        ];
        for order in orders {
            let keys = key_order(d, &order, &meta).expect("the table has a key");
            for limit in [1, 9, 50] {
                let req = request(&t, TABLE, &["id", "grp", "n"], limit);
                let expected = full(&s, &req, &keys);
                assert_eq!(expected.len(), 137);
                assert_eq!(
                    walk_forward(&s, &req, &keys),
                    expected,
                    "{}: forward, order {order:?}, page {limit}",
                    t.name()
                );
                assert_eq!(
                    walk_backward(&s, &req, &keys),
                    expected,
                    "{}: backward, order {order:?}, page {limit}",
                    t.name()
                );
            }
        }
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn keyset_pages_compute_virtual_columns() {
    const TABLE: &str = "phase14_keyset_virtual";
    for t in targets() {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let create = format!("CREATE TABLE {TABLE} (id int PRIMARY KEY)");
        ok(&t, &exec(&s, &create), &create);
        let insert = format!("INSERT INTO {TABLE} VALUES (1), (2), (3), (4), (5)");
        ok(&t, &exec(&s, &insert), &insert);
        let meta = block_on(s.table_columns(t.schema(), TABLE)).expect("columns");
        let keys = key_order(dialect_for(t.engine), &[], &meta).expect("the table has a key");
        let mut req = request(&t, TABLE, &["id", "tenfold"], 2);
        req.computed = vec![("tenfold".into(), "id * 10".into())];
        let first = request_page_zero(&s, &req, &keys);
        let after = Seek::After(first.last.expect("a full page"));
        let (rs, _) = block_on(s.fetch_keyset_page(&req, &keys, &after, &meta)).expect("page two");
        let cells: Vec<_> = rs.rows.iter().map(|r| r[1].as_str()).collect();
        assert_eq!(cells, [Some("30"), Some("40")], "{}", t.name());
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn a_composite_key_walks_with_a_row_comparison() {
    const TABLE: &str = "phase12_keyset_composite";
    for t in targets() {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let create = format!(
            "CREATE TABLE {TABLE} (region varchar(20) NOT NULL, id int NOT NULL, PRIMARY KEY (region, id))"
        );
        ok(&t, &exec(&s, &create), &create);
        let values: Vec<String> = (1..=90u32)
            .map(|i| format!("('r{}', {})", i % 3, (i * 7) % 40))
            .collect();
        let insert = format!("INSERT INTO {TABLE} VALUES {}", values.join(", "));
        ok(&t, &exec(&s, &insert), &insert);
        let meta = block_on(s.table_columns(t.schema(), TABLE)).expect("columns");
        let keys = key_order(dialect_for(t.engine), &[], &meta).expect("key");
        let req = request(&t, TABLE, &["region", "id"], 8);
        let expected = full(&s, &req, &keys);
        assert_eq!(walk_forward(&s, &req, &keys), expected, "{}", t.name());
        assert_eq!(walk_backward(&s, &req, &keys), expected, "{}", t.name());
        t.drop_table(&s, TABLE);
    }
}

#[test]
fn rows_inserted_during_a_walk_are_neither_skipped_nor_repeated() {
    const TABLE: &str = "phase12_keyset_concurrent";
    for t in targets() {
        let reader = t.connect();
        let writer = t.connect();
        t.drop_table(&reader, TABLE);
        let create = format!("CREATE TABLE {TABLE} (id int PRIMARY KEY, label text)");
        ok(&t, &exec(&reader, &create), &create);
        // Even ids exist before the walk; odd ids are inserted while it runs, on both sides of it.
        let values: Vec<String> = (0..200u32).map(|i| format!("({}, 'x')", i * 2)).collect();
        let insert = format!("INSERT INTO {TABLE} VALUES {}", values.join(", "));
        ok(&t, &exec(&reader, &insert), &insert);
        let meta = block_on(reader.table_columns(t.schema(), TABLE)).expect("columns");
        let keys = key_order(dialect_for(t.engine), &[], &meta).expect("key");
        let req = request(&t, TABLE, &["id", "label"], 25);
        let mut seen: Vec<i64> = Vec::new();
        let mut page = request_page_zero(&reader, &req, &keys);
        let mut step = 0;
        loop {
            seen.extend(page.ids.iter().map(|i| i.parse::<i64>().expect("int id")));
            let Some(last) = page.last.clone() else { break };
            // Between pages, another session adds a row behind the walk and one ahead of it.
            let at = seen.last().copied().unwrap_or(0);
            let behind = (at - 11).max(1) | 1;
            let ahead = (at + 13) | 1;
            for id in [behind, ahead] {
                let sql = if matches!(
                    t.engine,
                    saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb
                ) {
                    format!("INSERT IGNORE INTO {TABLE} VALUES ({id}, 'new')")
                } else {
                    format!("INSERT INTO {TABLE} VALUES ({id}, 'new') ON CONFLICT DO NOTHING")
                };
                ok(&t, &exec(&writer, &sql), &sql);
            }
            step += 1;
            page = fetch(&reader, &req, &keys, &Seek::After(last));
            if page.ids.is_empty() || step > 100 {
                break;
            }
        }
        let mut sorted = seen.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted,
            seen,
            "{}: rows came back in key order, none twice",
            t.name()
        );
        for even in (0..200).map(|i| i * 2) {
            assert!(seen.contains(&even), "{}: row {even} was skipped", t.name());
        }
        t.drop_table(&reader, TABLE);
    }
}

/// The engine's plan for a keyset page, as one string.
fn plan(
    t: &Target,
    s: &SessionHandle,
    req: &PageRequest,
    keys: &[KeyColumn],
    seek: &Seek,
) -> String {
    let d = dialect_for(t.engine);
    let q = build_keyset_query(d, req, keys, seek, &[]).expect("keyset query");
    let sql = d.explain_sql(&q.sql, false).expect("every engine explains");
    let rs = block_on(s.query_params(&sql, q.params)).expect("explain");
    rs.rows
        .iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn keyset_pages_are_read_from_an_index_without_a_sort() {
    const TABLE: &str = "phase12_keyset_index";
    for t in targets_skipping(
        &[saveslot_core::EngineKind::DuckDb],
        "DuckDB reads by scanning: it has no index that gives rows in order",
    ) {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let create = format!("CREATE TABLE {TABLE} (id int PRIMARY KEY, n int NOT NULL, pad text)");
        ok(&t, &exec(&s, &create), &create);
        let index = format!("CREATE INDEX {TABLE}_n ON {TABLE} (n, id)");
        ok(&t, &exec(&s, &index), &index);
        let insert = format!(
            "INSERT INTO {TABLE} SELECT g, g % 97, 'x' FROM ({}) AS s",
            t.series(20_000)
        );
        ok(&t, &exec(&s, &insert), &insert);
        let analyze = if matches!(
            t.engine,
            saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb
        ) {
            format!("ANALYZE TABLE {TABLE}")
        } else {
            format!("ANALYZE {TABLE}")
        };
        ok(&t, &exec(&s, &analyze), &analyze);
        let meta = block_on(s.table_columns(t.schema(), TABLE)).expect("columns");
        let d = dialect_for(t.engine);
        let req = request(&t, TABLE, &["id", "n", "pad"], 500);
        let cases: Vec<(Vec<(String, Dir)>, Seek)> = vec![
            (vec![], Seek::After(vec![Some("15000".into())])),
            (vec![], Seek::Before(vec![Some("15000".into())])),
            (vec![], Seek::End),
            (
                vec![("n".into(), Dir::Asc)],
                Seek::After(vec![Some("50".into()), Some("9000".into())]),
            ),
        ];
        for (order, seek) in cases {
            let keys = key_order(d, &order, &meta).expect("key");
            let p = plan(&t, &s, &req, &keys, &seek);
            let sorted = match t.engine {
                saveslot_core::EngineKind::Sqlite => p.contains("TEMP B-TREE"),
                saveslot_core::EngineKind::Cockroach => p.contains("• sort"),
                saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb => {
                    p.contains("filesort")
                }
                _ => p.contains("Sort"),
            };
            assert!(!sorted, "{}: {order:?} {seek:?} sorts:\n{p}", t.name());
            let full_scan = match t.engine {
                saveslot_core::EngineKind::Sqlite => {
                    !matches!(seek, Seek::End) && !p.contains("SEARCH")
                }
                saveslot_core::EngineKind::Cockroach => {
                    !matches!(seek, Seek::End) && p.contains("FULL SCAN")
                }
                // The `type` column of EXPLAIN: ALL is a full table scan.
                saveslot_core::EngineKind::MySql | saveslot_core::EngineKind::MariaDb => {
                    p.split_whitespace().any(|w| w == "ALL")
                }
                _ => !p.contains("Index"),
            };
            assert!(
                !full_scan,
                "{}: {order:?} {seek:?} scans everything:\n{p}",
                t.name()
            );
        }
        t.drop_table(&s, TABLE);
    }
}

/// Acceptance 1 of Phase 12 (< 300 ms per page at any depth), measured on the dev fixture `big`
/// (1M rows, `dev/fixtures/13_big_table.sql`); the 50M-row figure is measured by hand with the same
/// test after loading a bigger table. Run with `--ignored --nocapture`.
#[test]
#[ignore = "benchmark: needs the dev fixtures, prints timings"]
fn a_deep_keyset_page_costs_what_the_first_page_costs() {
    use std::time::Instant;
    for t in targets() {
        if t.engine == saveslot_core::EngineKind::Sqlite {
            continue;
        }
        let s = t.connect();
        let meta = block_on(s.table_columns(t.schema(), "big")).expect("the big fixture");
        let keys = key_order(dialect_for(t.engine), &[], &meta).expect("key");
        let columns: Vec<&str> = meta
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| c.name.as_str())
            .collect();
        let mut req = request(&t, "big", &columns, 500);
        req.order = key_sort(&keys);
        let time = |f: &mut dyn FnMut()| {
            let started = Instant::now();
            for _ in 0..5 {
                f();
            }
            started.elapsed() / 5
        };
        let first = time(&mut || {
            block_on(s.fetch_page(&req, &meta)).expect("first page");
        });
        let deep = Seek::After(vec![Some("990000".into())]);
        let keyset = time(&mut || {
            block_on(s.fetch_keyset_page(&req, &keys, &deep, &meta)).expect("keyset page");
        });
        let mut offset_req = req.clone();
        offset_req.offset = 990_000;
        let offset = time(&mut || {
            block_on(s.fetch_page(&offset_req, &meta)).expect("offset page");
        });
        let end = time(&mut || {
            block_on(s.fetch_keyset_page(&req, &keys, &Seek::End, &meta)).expect("end page");
        });
        eprintln!(
            "{}: first {first:?}, keyset at 990k {keyset:?}, end {end:?}, OFFSET 990k {offset:?}",
            t.name()
        );
        assert!(keyset.as_millis() < 300, "{}: {keyset:?}", t.name());
        assert!(end.as_millis() < 300, "{}: {end:?}", t.name());
    }
}
