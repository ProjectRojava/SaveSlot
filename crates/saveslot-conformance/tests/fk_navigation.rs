//! Phase 12e: foreign-key navigation (ADR-040). The links each engine describes, turned into
//! filters by `fk_nav::row_filters`, select the referenced row and the referencing rows, for a
//! composite key, and a NULL key navigates nowhere. Tables `phase12_fk_parent`/`phase12_fk_child`,
//! dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::fk_nav::{Direction, NavError, fk_links, row_filters};
use saveslot_core::{PageRequest, RelationRef, TableDescription, ValueFilter};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str =
    "the paged reads this test makes arrive in 16e (describe and foreign keys are read since 16d)";

const PARENT: &str = "phase12_fk_parent";
const CHILD: &str = "phase12_fk_child";

/// The first column of the rows of `table` selected by `filters`, ordered by `order_by`.
fn select(
    t: &Target,
    s: &SessionHandle,
    table: &RelationRef,
    column: &str,
    order_by: &str,
    filters: Vec<ValueFilter>,
) -> Vec<String> {
    let meta = block_on(s.table_columns(t.schema(), &table.name)).expect("columns");
    let req = PageRequest {
        computed: Vec::new(),
        table: table.clone(),
        columns: vec![column.into()],
        order: vec![],
        default_order: vec![order_by.into()],
        filter: None,
        value_filters: filters,
        limit: 100,
        offset: 0,
    };
    let (page, _) = block_on(s.fetch_page(&req, &meta)).expect("page");
    page.rows
        .iter()
        .filter_map(|r| Some(r.first()?.as_str()?.to_owned()))
        .collect()
}

/// A row of `desc` by its `id`-like first-column value, as `row_filters` reads it.
fn row<'a>(
    names: &'a [&'a str],
    values: &'a [Option<&'a str>],
) -> impl Fn(&str) -> Option<Option<String>> + 'a {
    move |c| {
        let i = names.iter().position(|n| *n == c)?;
        Some(values.get(i).copied().flatten().map(str::to_owned))
    }
}

fn describe(t: &Target, s: &SessionHandle, table: &str) -> TableDescription {
    block_on(s.describe_table(t.database(), t.schema(), table)).expect("describe")
}

#[test]
fn foreign_keys_lead_to_the_referenced_and_referencing_rows() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        t.drop_table(&s, CHILD);
        t.drop_table(&s, PARENT);
        for sql in [
            format!(
                "CREATE TABLE {PARENT} (region TEXT NOT NULL, code INTEGER NOT NULL, name TEXT, \
                 PRIMARY KEY (region, code))"
            ),
            format!(
                "CREATE TABLE {CHILD} (id INTEGER PRIMARY KEY, region TEXT, code INTEGER, \
                 CONSTRAINT phase12_fk_child_parent FOREIGN KEY (region, code) \
                 REFERENCES {PARENT} (region, code))"
            ),
            format!("INSERT INTO {PARENT} VALUES ('eu', 1, 'A'), ('eu', 2, 'B'), ('us', 1, 'C')"),
            format!(
                "INSERT INTO {CHILD} VALUES (1, 'eu', 1), (2, 'eu', 1), (3, 'us', 1), \
                 (4, NULL, NULL), (5, 'eu', 2)"
            ),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }

        // Child → parent: the referenced row.
        let child = describe(&t, &s, CHILD);
        let links = fk_links(&child, &[]);
        let out = links
            .iter()
            .find(|l| l.direction == Direction::Outgoing)
            .unwrap_or_else(|| panic!("{}: outgoing link {links:?}", t.name()));
        assert_eq!(out.other.name, PARENT, "{}", t.name());
        assert_eq!(out.columns, ["region", "code"], "{}", t.name());
        let cols = ["id", "region", "code"];
        let filters = row_filters(&child, out, row(&cols, &[Some("2"), Some("eu"), Some("1")]))
            .expect("filters");
        assert_eq!(
            select(&t, &s, &out.other, "name", "name", filters),
            ["A"],
            "{}: referenced row",
            t.name()
        );
        assert_eq!(
            row_filters(&child, out, row(&cols, &[Some("4"), None, None])),
            Err(NavError::NullKey("region".into())),
            "{}",
            t.name()
        );

        // Parent → children: the referencing rows.
        let parent = describe(&t, &s, PARENT);
        let links = fk_links(&parent, &[]);
        let inc = links
            .iter()
            .find(|l| l.direction == Direction::Incoming && l.other.name == CHILD)
            .unwrap_or_else(|| panic!("{}: incoming link {links:?}", t.name()));
        let pcols = ["region", "code", "name"];
        let filters = row_filters(
            &parent,
            inc,
            row(&pcols, &[Some("eu"), Some("1"), Some("A")]),
        )
        .expect("filters");
        assert_eq!(
            select(&t, &s, &inc.other, "id", "id", filters),
            ["1", "2"],
            "{}: referencing rows",
            t.name()
        );

        t.drop_table(&s, CHILD);
        t.drop_table(&s, PARENT);
    }
}
