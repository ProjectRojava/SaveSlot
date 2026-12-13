//! Golden-file test: `fetch_page` text output for the fixture types table on both servers.
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p saveslot-pg --test golden_types`.

mod common;

use saveslot_core::{PageRequest, RelationKind, RelationRef, primary_key};
use saveslot_pg::DriverRuntime;

fn render(url: &str) -> String {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    let cols = common::block_on(s.table_columns("public", "types_demo")).unwrap();
    let req = PageRequest {
        computed: Vec::new(),
        table: RelationRef {
            database: "x".into(),
            schema: "public".into(),
            name: "types_demo".into(),
            kind: RelationKind::Table,
        },
        columns: cols
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| c.name.clone())
            .collect(),
        order: vec![],
        default_order: primary_key(&cols).iter().map(|c| c.name.clone()).collect(),
        // Row 5 holds now() / gen_random_uuid(): not reproducible.
        filter: Some("id < 5".into()),
        value_filters: vec![],
        limit: 100,
        offset: 0,
    };
    let (rs, _) = common::block_on(s.fetch_page(&req, &cols)).unwrap();
    let mut out = String::new();
    out.push_str("# columns: name | type\n");
    for c in &rs.columns {
        out.push_str(&format!(
            "{} | {}\n",
            c.name,
            c.type_name.as_deref().unwrap_or("?")
        ));
    }
    for (i, row) in rs.rows.iter().enumerate() {
        out.push_str(&format!("\n# row {}\n", i + 1));
        for (c, cell) in rs.columns.iter().zip(row) {
            let v = match cell.as_str() {
                None => "NULL".to_owned(),
                Some(s) if s.len() > 60 => format!("<{} bytes> {}…", s.len(), &s[..40]),
                Some(s) => format!("{s:?}"),
            };
            out.push_str(&format!("{} = {v}\n", c.name));
        }
    }
    out
}

fn check(url: Option<String>, file: &str) {
    let Some(url) = url else { return };
    let got = render(&url);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(file);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden {}", path.display()));
    assert_eq!(
        got, want,
        "golden mismatch for {file}; re-run with UPDATE_GOLDEN=1 if intended"
    );
}

#[test]
fn postgres_types_golden() {
    check(common::pg_url(), "pg/types.txt");
}

#[test]
fn cockroach_types_golden() {
    check(common::crdb_url(), "crdb/types.txt");
}
