//! Phase 12d: filter-by-value conditions (ADR-037) select the same rows through every statement
//! built from a grid's filter (page, keyset page, count, export stream), with the values bound as
//! parameters. Table `phase12_value_filter`, dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::{
    EngineKind, PageRequest, RelationKind, RelationRef, Seek, StreamEvent, ValueFilter, ValueOp,
    build_export_query, dialect_for, key_order,
};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str = "the MySQL form of value filters is 16e";

const TABLE: &str = "phase12_value_filter";

fn vf(column: &str, type_name: &str, op: ValueOp, values: &[&str]) -> ValueFilter {
    ValueFilter {
        column: column.into(),
        type_name: type_name.into(),
        op,
        values: values.iter().map(|v| (*v).to_owned()).collect(),
    }
}

fn request(t: &Target, filter: Option<&str>, value_filters: Vec<ValueFilter>) -> PageRequest {
    PageRequest {
        computed: Vec::new(),
        table: RelationRef {
            database: t.database().to_owned(),
            schema: t.schema().to_owned(),
            name: TABLE.to_owned(),
            kind: RelationKind::Table,
        },
        columns: vec!["id".into()],
        order: vec![],
        default_order: vec!["id".into()],
        filter: filter.map(str::to_owned),
        value_filters,
        limit: 100,
        offset: 0,
    }
}

fn ids(rows: &[Vec<saveslot_core::Cell>]) -> Vec<i64> {
    rows.iter()
        .filter_map(|r| r.first()?.as_str()?.parse().ok())
        .collect()
}

/// The ids selected through each path; all must agree.
fn select(t: &Target, s: &SessionHandle, req: &PageRequest) -> Vec<i64> {
    let meta = block_on(s.table_columns(t.schema(), TABLE)).expect("columns");
    let (page, _) = block_on(s.fetch_page(req, &meta)).expect("page");
    let page = ids(&page.rows);

    let keys = key_order(dialect_for(t.engine), &[], &meta).expect("key");
    let (keyset, _) =
        block_on(s.fetch_keyset_page(req, &keys, &Seek::After(vec![Some("0".into())]), &meta))
            .expect("keyset page");
    assert_eq!(ids(&keyset.rows), page, "{}: keyset page", t.name());

    let count =
        block_on(s.count_exact(&req.table, &req.filter, &req.value_filters)).expect("count");
    assert_eq!(count, page.len() as i64, "{}: count", t.name());

    let q = build_export_query(
        dialect_for(t.engine),
        &req.table,
        &["id".to_owned()],
        &[("id".to_owned(), saveslot_core::Dir::Asc)],
        &req.filter,
        &req.value_filters,
    )
    .expect("export query");
    // A dedicated session, as the exporter uses: a stream keeps its session busy.
    let export = t.connect();
    let mut stream = block_on(export.stream(&q.sql, q.params, 1000, false)).expect("stream");
    let mut streamed = vec![];
    loop {
        match block_on(stream.next()) {
            StreamEvent::Rows(rows) => streamed.extend(ids(&rows)),
            StreamEvent::Failed(e) => panic!("{}: export failed: {e}", t.name()),
            StreamEvent::Done => break,
            StreamEvent::Columns(_) => {}
        }
    }
    assert_eq!(streamed, page, "{}: export", t.name());
    page
}

#[test]
fn value_filters_select_the_same_rows_in_pages_counts_and_exports() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let sqlite = t.engine == EngineKind::Sqlite;
        let (total_type, create) = if sqlite {
            (
                "NUMERIC",
                format!("CREATE TABLE {TABLE} (id INTEGER PRIMARY KEY, name TEXT, total NUMERIC)"),
            )
        } else {
            (
                "numeric(10,2)",
                format!(
                    "CREATE TABLE {TABLE} (id int PRIMARY KEY, name text, total numeric(10,2), doc json)"
                ),
            )
        };
        ok(&t, &exec(&s, &create), &create);
        let insert = if sqlite {
            format!(
                "INSERT INTO {TABLE} VALUES (1, 'it''s', 9.5), (2, '50% off', 10), \
                 (3, '50_ off', 100.25), (4, NULL, NULL), (5, 'plain', 2)"
            )
        } else {
            format!(
                "INSERT INTO {TABLE} VALUES (1, 'it''s', 9.5, '{{\"a\": 1}}'), \
                 (2, '50% off', 10, '[]'), (3, '50_ off', 100.25, NULL), (4, NULL, NULL, NULL), \
                 (5, 'plain', 2, '[]')"
            )
        };
        ok(&t, &exec(&s, &insert), &insert);
        let text = if sqlite { "TEXT" } else { "text" };
        let cases: Vec<(Vec<ValueFilter>, Vec<i64>)> = vec![
            (vec![vf("name", text, ValueOp::Eq, &["it's"])], vec![1]),
            (
                vec![vf("name", text, ValueOp::NotEq, &["it's"])],
                vec![2, 3, 5],
            ),
            (
                vec![vf("name", text, ValueOp::StartsWith, &["50%"])],
                vec![2],
            ),
            (
                vec![vf("name", text, ValueOp::StartsWith, &["50_"])],
                vec![3],
            ),
            (
                vec![vf("total", total_type, ValueOp::Gt, &["9.50"])],
                vec![2, 3],
            ),
            (
                vec![vf("total", total_type, ValueOp::Lt, &["10"])],
                vec![1, 5],
            ),
            (
                vec![vf("id", "integer", ValueOp::In, &["5", "1", "9"])],
                vec![1, 5],
            ),
            (vec![vf("name", text, ValueOp::IsNull, &[])], vec![4]),
            // Quick filters: an inclusive range (typed, so 10 < 100.25) and case-insensitive
            // contains with LIKE wildcards taken literally.
            (
                vec![
                    vf("total", total_type, ValueOp::AtLeast, &["9.5"]),
                    vf("total", total_type, ValueOp::AtMost, &["10"]),
                ],
                vec![1, 2],
            ),
            (
                vec![vf("name", text, ValueOp::Contains, &["% OFF"])],
                vec![2],
            ),
            (vec![vf("name", text, ValueOp::Contains, &["LAI"])], vec![5]),
            (
                vec![
                    vf("total", total_type, ValueOp::IsNotNull, &[]),
                    vf("total", total_type, ValueOp::Gt, &["5"]),
                ],
                vec![1, 2, 3],
            ),
        ];
        for (filters, want) in cases {
            let label = filters.iter().map(ValueFilter::label).collect::<Vec<_>>();
            let got = select(&t, &s, &request(&t, None, filters));
            assert_eq!(got, want, "{}: {label:?}", t.name());
        }
        // ANDed with the free-text filter, whose own text is not renumbered.
        let got = select(
            &t,
            &s,
            &request(
                &t,
                Some("id < 3"),
                vec![vf("total", total_type, ValueOp::Gt, &["5"])],
            ),
        );
        assert_eq!(got, vec![1, 2], "{}: with a text filter", t.name());
        if !sqlite {
            // `json` has no `=` on PostgreSQL: the cell's own text is compared.
            let got = select(
                &t,
                &s,
                &request(&t, None, vec![vf("doc", "json", ValueOp::Eq, &["[]"])]),
            );
            assert_eq!(got, vec![2, 5], "{}: json", t.name());
        }
        t.drop_table(&s, TABLE);
    }
}
