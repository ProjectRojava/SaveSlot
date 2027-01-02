//! The "other program" of the lock tests: opens a DuckDB file (read-only with `read`), prints `ok`
//! or the refusal, and keeps the file open until its input ends.

use std::io::{Read as _, Write as _};

use duckdb::{AccessMode, Config, Connection};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next() else { return };
    let mode = if args.next().is_some_and(|a| a == "read") {
        AccessMode::ReadOnly
    } else {
        AccessMode::ReadWrite
    };
    let opened = Config::default()
        .enable_autoload_extension(false)
        .and_then(|c| c.access_mode(mode))
        .and_then(|c| Connection::open_with_flags(path, c));
    let answer = match &opened {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.to_string().replace('\n', " "),
    };
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{answer}");
    let _ = out.flush();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}
