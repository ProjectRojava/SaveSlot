//! Corpus gates (Phase 11m): every SQL file we can find must parse without panicking into a tree
//! that holds every byte, and must format idempotently with every token and comment kept.
//!
//! The built-in corpus is the repository's own SQL (fixtures and recovery cases). A larger corpus,
//! fetched by `crates/saveslot-sql/corpus/fetch.sh` and never committed, is read from the
//! directory in `SAVESLOT_SQL_CORPUS`; the ratio of files that parse without errors must then
//! reach `SAVESLOT_SQL_CORPUS_MIN_PARSED` (default 0.99).

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use saveslot_sql::{Dialect, parse};

use crate::FormatStyle;
use crate::invariants::{check_format, check_parse};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sql_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sql_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "sql") {
            out.push(path);
        }
    }
}

fn dialect_of(path: &Path) -> Dialect {
    let p = path.to_string_lossy().to_lowercase();
    if p.contains("sqlite") {
        Dialect::Sqlite
    } else if p.contains("crdb") || p.contains("cockroach") {
        Dialect::CockroachDb
    } else {
        Dialect::Postgres
    }
}

fn known_unparsed() -> Vec<String> {
    fs::read_to_string(workspace_root().join("crates/saveslot-sql/corpus/known-unparsed.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

#[derive(Default)]
struct Report {
    files: usize,
    parsed_clean: usize,
    violations: Vec<String>,
    with_errors: Vec<String>,
}

fn run_corpus(files: &[PathBuf], root: &Path) -> Report {
    let style = FormatStyle::default();
    let mut report = Report::default();
    for path in files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        // Names are compared with `known-unparsed.txt` and `tests/recovery/`, written with `/`.
        let name = path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
            .replace('\\', "/");
        let dialect = dialect_of(path);
        report.files += 1;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let clean = parse(&text, dialect).errors().is_empty();
            let mut problems = Vec::new();
            if let Err(e) = check_parse(&text, dialect) {
                problems.push(format!("parse: {e}"));
            }
            if clean && let Err(e) = check_format(&text, dialect, &style) {
                problems.push(format!("format: {e}"));
            }
            (clean, problems)
        }));
        match outcome {
            Ok((clean, problems)) => {
                if clean {
                    report.parsed_clean += 1;
                } else {
                    report.with_errors.push(name.clone());
                }
                report
                    .violations
                    .extend(problems.into_iter().map(|p| format!("{name}: {p}")));
            }
            Err(_) => report.violations.push(format!("{name}: panicked")),
        }
    }
    report
}

#[test]
fn the_repositorys_own_sql_parses_and_formats_cleanly() {
    let root = workspace_root();
    let mut files = Vec::new();
    sql_files(&root.join("dev/fixtures"), &mut files);
    sql_files(&root.join("crates/saveslot-sql/tests/recovery"), &mut files);
    assert!(files.len() > 20, "the built-in corpus went missing");
    let report = run_corpus(&files, &root);
    assert!(report.violations.is_empty(), "{:#?}", report.violations);
    // Recovery cases are broken on purpose; fixtures are not.
    let allowed = known_unparsed();
    let unexpected: Vec<_> = report
        .with_errors
        .iter()
        .filter(|n| !n.contains("tests/recovery/") && !allowed.contains(n))
        .collect();
    assert!(
        unexpected.is_empty(),
        "files with syntax errors that are not in known-unparsed.txt: {unexpected:#?}"
    );
}

#[test]
fn the_external_corpus_meets_its_thresholds() {
    let Ok(dir) = std::env::var("SAVESLOT_SQL_CORPUS") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let mut files = Vec::new();
    sql_files(&dir, &mut files);
    assert!(!files.is_empty(), "no .sql files under {}", dir.display());
    let report = run_corpus(&files, &dir);
    assert!(report.violations.is_empty(), "{:#?}", report.violations);
    let allowed = known_unparsed();
    let unlisted: Vec<_> = report
        .with_errors
        .iter()
        .filter(|n| !allowed.contains(n))
        .collect();
    let ratio = report.parsed_clean as f64 / report.files as f64;
    let min: f64 = std::env::var("SAVESLOT_SQL_CORPUS_MIN_PARSED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.99);
    eprintln!(
        "corpus: {} files, {:.2}% parse without errors, {} not on the allow-list",
        report.files,
        ratio * 100.0,
        unlisted.len()
    );
    assert!(
        ratio >= min,
        "only {:.2}% of {} files parse cleanly (minimum {:.2}%); first failures: {:#?}",
        ratio * 100.0,
        report.files,
        min * 100.0,
        &unlisted[..unlisted.len().min(20)]
    );
}

/// The stable-toolchain stand-in for the fuzz targets (`fuzz/`): corpus files cut, spliced and
/// shuffled at deterministic positions must keep the invariants. It runs with every `cargo test`,
/// so the targets' properties never rot between fuzzing sessions.
#[test]
fn damaged_corpus_files_keep_the_invariants() {
    let root = workspace_root();
    let mut files = Vec::new();
    sql_files(&root.join("dev/fixtures"), &mut files);
    sql_files(&root.join("crates/saveslot-sql/tests/recovery"), &mut files);
    let style = FormatStyle::default();
    let mut failures = Vec::new();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        // Files over 40 KiB (bulk-insert fixtures) add time, not new shapes.
        let text: String = text.chars().take(40_000).collect();
        let dialect = dialect_of(&path);
        let cuts: Vec<usize> = text
            .char_indices()
            .map(|(i, _)| i)
            .step_by((text.len() / 40).max(1))
            .collect();
        for (n, &at) in cuts.iter().enumerate() {
            let other = cuts[(n * 7 + 3) % cuts.len()];
            let (lo, hi) = (at.min(other), at.max(other));
            let variants = [
                text[..at].to_owned(),
                text[at..].to_owned(),
                format!("{}{}", &text[..lo], &text[hi..]),
                format!("{}{}{}", &text[..hi], &text[lo..hi], &text[hi..]),
            ];
            for v in variants {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    check_parse(&v, dialect)?;
                    check_format(&v, dialect, &style)?;
                    Ok::<(), String>(())
                }));
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => failures.push(format!("{}: {e}: {v:?}", path.display())),
                    Err(_) => failures.push(format!("{}: panicked: {v:?}", path.display())),
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{:#?}",
        &failures[..failures.len().min(5)]
    );
}
