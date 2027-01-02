//! What it takes for DuckDB never to download or load code. Runs offline: "connection" in an
//! answer means DuckDB tried.
use duckdb::Connection;
use saveslot_spike_duckdb::*;
const TRY: [&str; 9] = [
    "INSTALL httpfs",
    "INSTALL httpfs FROM 'http://localhost:1'",
    "LOAD httpfs",
    "UPDATE EXTENSIONS",
    "SET autoinstall_known_extensions = true",
    "SELECT * FROM read_xlsx('a.xlsx')",
    "SELECT * FROM read_csv('https://example.invalid/a.csv')",
    "ATTACH 'https://example.invalid/x.db'",
    "SET enable_external_access = true",
];
fn main() {
    let c = memory();
    TRY.iter().for_each(|s| show("auto-install off ", &c, s));
    let cfg = config()
        .with("allow_community_extensions", "false")
        .unwrap()
        .with("allow_extension_repositories", "forbidden")
        .unwrap();
    let c = Connection::open_with_flags("locked.duckdb", cfg).unwrap();
    for s in [
        "SET allowed_directories = ['/']",
        "SET enable_external_access = false",
        "SET custom_extension_repository = '/nonexistent'",
        "SET autoinstall_extension_repository = '/nonexistent'",
    ] {
        show("lock ", &c, s);
    }
    let names: Vec<_> = rows(&c, "SELECT name FROM duckdb_settings()")
        .unwrap()
        .into_iter()
        .filter(|n| {
            ![
                "extension",
                "external_access",
                "allowed_",
                "lock_configuration",
            ]
            .iter()
            .any(|w| n.contains(w))
        })
        .map(|n| format!("'{n}'"))
        .collect();
    let list = format!("SET allowed_configs = [{}]", names.join(", "));
    println!(
        "lock [allowed_configs, {} names] {:?}",
        names.len(),
        c.execute_batch(&list).map_err(|e| e.to_string())
    );
    show("lock ", &c, "SET lock_configuration = true");
    TRY.iter().for_each(|s| show("locked ", &c, s));
    for s in [
        "SET threads = 2",
        "SET TimeZone = 'UTC'",
        "SET errors_as_json = true",
        "SET search_path = 'main'",
        "SET allowed_configs = ['x']",
        "CREATE TABLE t AS SELECT i FROM range(1000) r(i)",
        "CHECKPOINT",
        "COPY t TO 'out.parquet'",
        "SELECT count(*)::VARCHAR FROM 'out.parquet'",
        "COPY t TO 'out.csv'",
        "SELECT count(*)::VARCHAR FROM read_csv('out.csv')",
        "ATTACH 'second.duckdb' AS second",
        "USE second",
        "SELECT current_database()",
    ] {
        show("still works? ", &c, s);
    }
    let d = c.try_clone().unwrap();
    show("another session ", &d, "INSTALL httpfs");
    show(
        "another session ",
        &d,
        "SELECT current_database(), current_setting('TimeZone'), current_setting('errors_as_json')::VARCHAR",
    );
    show(
        "another session ",
        &d,
        "SELECT count(*)::VARCHAR FROM second.information_schema.tables",
    );
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
    println!("files left in the home folder: {:?}", files(&home));
}
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] })
        .collect()
}
