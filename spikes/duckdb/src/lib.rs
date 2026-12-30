//! Shared by the probes: open DuckDB and print what a statement answers.
use duckdb::{Config, Connection, types::ValueRef};

pub fn config() -> Config {
    Config::default().enable_autoload_extension(false).unwrap()
}

pub fn memory() -> Connection {
    Connection::open_in_memory_with_flags(config()).unwrap()
}

/// Every row of `sql` as text, or the error.
pub fn rows(c: &Connection, sql: &str) -> Result<Vec<String>, String> {
    let mut s = c.prepare(sql).map_err(|e| format!("prepare: {e}"))?;
    let mut r = s.query([]).map_err(|e| format!("run: {e}"))?;
    let mut out = vec![];
    while let Some(row) = r.next().map_err(|e| format!("row: {e}"))? {
        let mut cells = vec![];
        while let Ok(v) = row.get_ref(cells.len()) {
            cells.push(match v {
                ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                other => format!("{other:?}"),
            });
        }
        out.push(cells.join(" | "));
    }
    Ok(out)
}

pub fn show(label: &str, c: &Connection, sql: &str) {
    let text = match rows(c, sql) {
        Ok(r) if r.is_empty() => "ok, no rows".to_owned(),
        Ok(r) => r.join(" // "),
        Err(e) => format!("ERROR {}", e.replace('\n', " ")),
    };
    let short: String = text.chars().take(300).collect();
    println!("{label}[{sql}] {short}");
}

/// What a second program gets when it opens `path`.
pub fn other_program(path: &std::path::Path) -> String {
    let hold = std::env::current_exe().unwrap().with_file_name("hold");
    let out = std::process::Command::new(hold).arg(path).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .replace('\n', "; ")
}
