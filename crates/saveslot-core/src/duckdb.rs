//! DuckDB's SQL shape (ADR-109). Pure: the driver is `saveslot-duckdb`.

use std::path::Path;

use crate::dialect::Dialect;
use crate::engine::EngineKind;
use crate::page::Dir;

/// What to say when another program holds `file`, from DuckDB's `message`: who it is, and that
/// reading would work when DuckDB says so. `None` when the refusal is about something else, which
/// DuckDB's own words tell better.
pub fn lock_refusal(file: &Path, message: &str) -> Option<String> {
    // macOS and Linux say the first, Windows the second, with each program on a line of its own.
    let holder = ["Conflicting lock is held in ", "File is already open in "]
        .iter()
        .find_map(|said| message.split_once(said).map(|(_, rest)| rest))?;
    let holder = holder.trim_start().lines().next().unwrap_or_default();
    let pid_of = |text: &str| {
        let digits = text.split(|c: char| !c.is_ascii_digit()).next();
        digits.filter(|d| !d.is_empty()).map(str::to_owned)
    };
    let who = match holder.split_once(" (PID ") {
        Some((program, rest)) => pid_of(rest).map(|pid| format!(" ({program}, process {pid})")),
        None => holder
            .strip_prefix("PID ")
            .and_then(pid_of)
            .map(|pid| format!(" (process {pid})")),
    }
    .unwrap_or_default();
    let advice = if message.contains("open this database in read-only mode") {
        "Close it there, or open the file read-only."
    } else {
        "Close it there."
    };
    let file = file.display();
    Some(format!("{file} is open in another program{who}. {advice}"))
}

#[derive(Debug)]
pub struct DuckDbDialect;

const TYPES: &[&str] = &[
    "bigint",
    "bit",
    "blob",
    "boolean",
    "date",
    "decimal",
    "double",
    "float",
    "hugeint",
    "integer",
    "interval",
    "json",
    "smallint",
    "time",
    "timestamp",
    "timestamp with time zone",
    "tinyint",
    "ubigint",
    "uinteger",
    "usmallint",
    "utinyint",
    "uuid",
    "varchar",
];

/// A bare `BLOB`, whose text is `\x` hex as on the other engines. Inside a list or struct it keeps
/// DuckDB's own text, which reads back as well.
fn is_blob(type_name: &str) -> bool {
    type_name.trim().eq_ignore_ascii_case("blob")
}

/// Whether a type, as DuckDB spells it, is or contains a `UNION` or `VARIANT`. Quoted parts are
/// field names and enum labels. An unquoted field may be called `variant`, but then its type
/// follows.
fn keeps_no_type(type_name: &str) -> bool {
    let mut plain = String::with_capacity(type_name.len());
    let mut quote = None;
    for c in type_name.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                plain.push(' ');
            }
            None => plain.push(c.to_ascii_uppercase()),
        }
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut rest = plain.as_str();
    while let Some(start) = rest.find(is_word) {
        let word_on = &rest[start..];
        let (word, after) =
            word_on.split_at(word_on.find(|c| !is_word(c)).unwrap_or(word_on.len()));
        let next = after.trim_start().chars().next();
        match word {
            "UNION" if next == Some('(') => return true,
            "VARIANT" if matches!(next, None | Some(')' | ',' | '[')) => return true,
            _ => rest = after,
        }
    }
    false
}

impl Dialect for DuckDbDialect {
    fn engine(&self) -> EngineKind {
        EngineKind::DuckDb
    }
    fn text_expr(&self, expr: &str) -> String {
        format!("{expr}::VARCHAR")
    }
    fn typed_param(&self, n: usize, type_name: &str) -> String {
        if is_blob(type_name) {
            format!(
                "CASE WHEN starts_with(${n}::VARCHAR, '\\x') THEN unhex(substr(${n}::VARCHAR, 3)) \
                 ELSE encode(${n}::VARCHAR) END"
            )
        } else {
            format!("${n}::VARCHAR::{type_name}")
        }
    }
    fn text_param(&self, n: usize) -> String {
        format!("${n}::VARCHAR")
    }
    fn select_expr(&self, quoted_column: &str, type_name: &str) -> String {
        if is_blob(type_name) {
            format!("'\\x' || lower(hex({quoted_column}))")
        } else {
            self.text_expr(quoted_column)
        }
    }
    fn exact_text_expr(&self, quoted_column: &str, type_name: &str) -> String {
        self.select_expr(quoted_column, type_name)
    }
    /// Backslashes are not special in DuckDB strings.
    fn literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }
    fn default_schema(&self) -> &'static str {
        "main"
    }
    /// As a string: DuckDB splits an identifier here again and stumbles over its quotes, and `USE`
    /// would prefer a database of that name.
    fn choose_schema_sql(&self, schema: &str) -> Option<String> {
        let quoted = self.quote_ident(schema).ok()?;
        Some(format!("SET search_path = {}", self.literal(&quoted)))
    }
    fn set_setting_sql(&self, name: &str, value: &str) -> String {
        format!("SET GLOBAL {name} = {}", self.literal(value))
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        TYPES
    }
    /// The driver enforces it (ADR-109 §4).
    fn read_only_session_sql(&self) -> Option<&'static str> {
        None
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        Some(if analyze {
            format!("EXPLAIN (ANALYZE, FORMAT json) {stmt}")
        } else {
            format!("EXPLAIN (FORMAT json) {stmt}")
        })
    }
    fn nulls_first_when_ascending(&self) -> bool {
        false
    }
    /// DuckDB puts NULLs last in both directions, but a page read backwards must be the exact
    /// reverse of one read forwards.
    fn order_nulls(&self, dir: Dir) -> &'static str {
        match dir {
            Dir::Asc => " NULLS LAST",
            Dir::Desc => " NULLS FIRST",
        }
    }
    fn read_only_type(&self, type_name: &str) -> Option<&'static str> {
        keeps_no_type(type_name).then_some("DuckDB's text for it does not keep each value's type")
    }
    /// `UPDATE … RETURNING` fails with a false foreign key error on a table that another refers to
    /// (ADR-109 §11), so the driver counts.
    fn counts_rows_by_returning(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::duckdb::lock_refusal;
    use crate::{
        Capabilities, ConnectionProfile, Dialect, Dir, DuckDbOpenMode, DuckDbSettings, EngineKind,
        SqliteSettings, dialect_for,
    };
    use std::path::Path;

    fn duck() -> &'static dyn Dialect {
        dialect_for(EngineKind::DuckDb)
    }

    #[test]
    fn duckdb_offers_what_an_embedded_engine_without_savepoints_can() {
        use Capabilities as C;
        assert_eq!(
            EngineKind::DuckDb.capabilities(),
            C::LOCAL_FILE
                | C::TRANSACTIONS
                | C::MULTIPLE_DATABASES
                | C::SCHEMAS
                | C::SERVER_CANCEL
                | C::STATEMENT_TIMEOUT
                | C::COMMENTS
                | C::RETURNING
                | C::UPDATE_DEFAULT
                | C::TRANSACTIONAL_DDL
                | C::RUNS_STATEMENTS
        );
    }

    #[test]
    fn only_sqlite_backs_up_its_file_and_goes_on_after_a_refused_row() {
        for e in EngineKind::ALL {
            for only in [
                Capabilities::FILE_BACKUP,
                Capabilities::ROW_ERRORS_KEEP_TRANSACTION,
            ] {
                assert_eq!(
                    e.capabilities().contains(only),
                    e == EngineKind::Sqlite,
                    "{e:?}"
                );
            }
        }
    }

    #[test]
    fn duckdb_values_travel_as_text() {
        let d = duck();
        assert_eq!(d.typed_param(2, "INTEGER[]"), "$2::VARCHAR::INTEGER[]");
        // Without `\x` it is text and stays as typed, not cut short and read as hex.
        assert_eq!(
            d.typed_param(1, "BLOB"),
            "CASE WHEN starts_with($1::VARCHAR, '\\x') THEN unhex(substr($1::VARCHAR, 3)) \
             ELSE encode($1::VARCHAR) END"
        );
        assert_eq!(d.typed_param(1, "BLOB[]"), "$1::VARCHAR::BLOB[]");
        assert_eq!(d.text_param(1), "$1::VARCHAR");
        let hex = "'\\x' || lower(hex(\"b\"))";
        assert_eq!(d.select_expr("\"b\"", "BLOB"), hex);
        assert_eq!(d.select_expr("\"b\"", "blob"), hex);
        assert_eq!(d.exact_text_expr("\"b\"", "BLOB"), hex);
        assert_eq!(d.select_expr("\"n\"", "HUGEINT"), "\"n\"::VARCHAR");
        assert_eq!(d.literal("a\\b'c"), "'a\\b''c'");
        assert_eq!(d.default_schema(), "main");
        assert_eq!(
            d.choose_schema_sql("my \"x'").as_deref(),
            Some("SET search_path = '\"my \"\"x\'\'\"'")
        );
        assert!(!d.counts_rows_by_returning() && d.insert_returning());
        assert!(d.read_only_session_sql().is_none());
        assert_eq!(
            (d.order_nulls(Dir::Asc), d.order_nulls(Dir::Desc)),
            (" NULLS LAST", " NULLS FIRST")
        );
        assert!(!d.nulls_first_when_ascending());
        assert_eq!(
            d.explain_sql("SELECT 1", true).as_deref(),
            Some("EXPLAIN (ANALYZE, FORMAT json) SELECT 1")
        );
    }

    #[test]
    fn the_other_engines_leave_the_order_of_nulls_to_the_server() {
        for e in EngineKind::ALL
            .into_iter()
            .filter(|e| *e != EngineKind::DuckDb)
        {
            let d = dialect_for(e);
            assert_eq!(
                (d.order_nulls(Dir::Asc), d.order_nulls(Dir::Desc)),
                ("", "")
            );
            assert_eq!(d.read_only_type("UNION(n INTEGER)"), None);
        }
    }

    #[test]
    fn a_duckdb_union_or_variant_column_is_read_only_at_any_depth() {
        let d = duck();
        for t in [
            "UNION(n INTEGER, s VARCHAR)",
            "UNION(n INTEGER)[]",
            "STRUCT(a VARIANT)",
            "MAP(VARCHAR, union(a integer))",
            "VARIANT",
        ] {
            assert_eq!(
                d.read_only_type(t),
                Some("DuckDB's text for it does not keep each value's type"),
                "{t}"
            );
        }
        // Names inside a type are not types, and neither are enum labels.
        for t in [
            "STRUCT(\"UNION\" INTEGER)",
            "STRUCT(\"a\"\" VARIANT\" INTEGER)",
            "ENUM('UNION', 'it''s a VARIANT')",
            "STRUCT(reunion INTEGER, variant_id BIGINT)",
            "VARCHAR",
        ] {
            assert_eq!(d.read_only_type(t), None, "{t}");
        }
    }

    #[test]
    fn blobs_are_copied_as_the_bytes_they_show() {
        use crate::display::TypeClass;
        use crate::extract::sql_literal;
        let lit = |v| sql_literal(duck(), TypeClass::Bytea, Some(v));
        assert_eq!(lit("\\x00ff"), "unhex('00ff')");
        assert_eq!(lit("plain"), "'plain'");
    }

    #[test]
    fn duckdb_types_are_never_called_exact_on_another_engine() {
        use crate::type_map::{Fidelity, map_type};
        let map = |from, to, t| {
            let m = map_type(from, to, t);
            (m.name, m.fidelity)
        };
        let (pg, dk) = (EngineKind::Postgres, EngineKind::DuckDb);
        assert_eq!(
            map(pg, dk, "integer"),
            ("integer".into(), Fidelity::Approximate)
        );
        assert_eq!(
            map(dk, pg, "BIGINT"),
            ("bigint".into(), Fidelity::Approximate)
        );
        assert_eq!(map(dk, dk, "HUGEINT"), ("HUGEINT".into(), Fidelity::Exact));
    }

    #[test]
    fn what_a_later_plan_brings_is_refused_or_not_offered() {
        use crate::maintenance::{Target, offered};
        let database = Target::Database("sales".into());
        assert!(offered(EngineKind::DuckDb, &database).is_empty());
        let on = crate::plan::ExplainOn {
            engine: EngineKind::DuckDb,
            caps: EngineKind::DuckDb.capabilities(),
            server_version: "2.0.1",
            in_transaction: false,
            read_only: false,
            transactional: true,
        };
        let class = crate::GuardClass::Read;
        let refused = crate::plan::explain_request("SELECT 1", class, false, &on).unwrap_err();
        assert_eq!(refused.0, "Explain is not available for DuckDB yet.");
    }

    #[test]
    fn no_database_of_the_user_is_taken_for_a_system_one() {
        use crate::schema::is_system_database;
        assert!(is_system_database(EngineKind::DuckDb, "system"));
        assert!(is_system_database(EngineKind::DuckDb, "temp"));
        assert!(!is_system_database(EngineKind::DuckDb, "templates"));
    }

    #[test]
    fn a_file_held_elsewhere_is_said_in_saveslots_words() {
        let said = |message: &str| lock_refusal(Path::new("/a.duckdb"), message);
        // macOS and Linux.
        let unix = "IO Error: Could not set lock on file \"/a.duckdb\": Conflicting lock is held in \
                    /Apps/A (beta).app/a (PID 71) by user ana";
        assert_eq!(
            said(&format!("{unix}. See also https://duckdb.org")).as_deref(),
            Some(
                "/a.duckdb is open in another program (/Apps/A (beta).app/a, process 71). \
                 Close it there."
            )
        );
        assert!(
            said(&format!(
                "{unix}. However, you would be able to open this database in read-only mode, e.g."
            ))
            .unwrap()
            .ends_with("Close it there, or open the file read-only.")
        );
        // Windows lists each program on a line of its own.
        let windows = "IO Error: Cannot open file \"/a.duckdb\": in use.\n\
                       File is already open in \nC:\\b.exe (PID 5)\nC:\\c.exe (PID 6)";
        assert_eq!(
            said(windows).as_deref(),
            Some("/a.duckdb is open in another program (C:\\b.exe, process 5). Close it there.")
        );
        // DuckDB does not always learn the program's name.
        let unnamed =
            "IO Error: Could not set lock on file \"x\": Conflicting lock is held in PID 9";
        assert_eq!(
            said(unnamed).as_deref(),
            Some("/a.duckdb is open in another program (process 9). Close it there.")
        );
        assert_eq!(
            said("IO Error: Could not set lock on file \"x\": Conflicting lock is held in ?")
                .as_deref(),
            Some("/a.duckdb is open in another program. Close it there.")
        );
        // Not a lock held by someone: DuckDB's own words say more.
        for other in [
            "IO Error: Could not set lock on file \"x\": File locks are not supported for this file system",
            "IO Error: The file \"x\" exists, but it is not a valid DuckDB database file!",
        ] {
            assert_eq!(said(other), None, "{other}");
        }
    }

    #[test]
    fn a_duckdb_profile_opens_a_file_or_memory() {
        let missing = std::env::temp_dir().join("phase19_nowhere/sales.duckdb");
        let mut p = ConnectionProfile::duckdb("Sales", DuckDbSettings::new(&missing));
        assert_eq!(p.engine, EngineKind::DuckDb);
        assert_eq!(p.file_path(), Some(missing.as_path()));
        assert_eq!(p.database, "sales");
        assert_eq!(p.summary(), missing.display().to_string());
        assert_eq!(
            p.validate().unwrap_err().to_string(),
            format!(
                "invalid input: database file not found: {}",
                missing.display()
            )
        );
        assert_eq!(p.missing_files(), [missing.as_path()]);

        p.duckdb.as_mut().unwrap().open_mode = DuckDbOpenMode::Create;
        p.validate().unwrap();
        p.read_only = true;
        assert!(p.validate().is_err(), "a read-only profile creates nothing");

        let mut p = ConnectionProfile::duckdb("Scratch", DuckDbSettings::in_memory());
        p.validate().unwrap();
        assert_eq!((p.file_path(), p.summary().as_str()), (None, "in memory"));
        assert_eq!(p.database, "memory");
        assert!(p.missing_files().is_empty());
        // Nothing to point elsewhere.
        p.set_file_path("/x".into());
        assert_eq!(p.file_path(), None);
        assert!(p.duckdb.as_ref().unwrap().path.as_os_str().is_empty());
    }

    #[test]
    fn a_read_only_open_mode_makes_a_read_only_profile() {
        let mut settings = DuckDbSettings::new("/a.duckdb");
        settings.open_mode = DuckDbOpenMode::ReadOnly;
        assert!(ConnectionProfile::duckdb("a", settings).read_only);
    }

    #[test]
    fn duckdb_profiles_are_the_same_target_when_they_open_the_same_file() {
        let file = |p: &str| ConnectionProfile::duckdb("x", DuckDbSettings::new(p));
        assert!(file("/a").same_target(&file("/a")));
        assert!(!file("/a").same_target(&file("/b")));
        let sqlite = ConnectionProfile::sqlite("x", SqliteSettings::new("/a"));
        assert!(!file("/a").same_target(&sqlite) && !sqlite.same_target(&file("/a")));
        // Each in-memory database is its own.
        let memory = || ConnectionProfile::duckdb("m", DuckDbSettings::in_memory());
        assert!(!memory().same_target(&memory()));
    }

    #[test]
    fn settings_of_another_engine_in_the_file_are_not_used() {
        let mut p = ConnectionProfile::duckdb("d", DuckDbSettings::new("/d"));
        p.sqlite = Some(SqliteSettings::new("/l"));
        assert_eq!(p.file_path(), Some(Path::new("/d")));
        p.set_file_path("/moved".into());
        assert_eq!(p.duckdb.as_ref().unwrap().path, Path::new("/moved"));
        p.engine = EngineKind::Sqlite;
        assert_eq!(p.file_path(), Some(Path::new("/l")));
        // Without any, nothing is said to be in memory.
        p.sqlite = None;
        assert_ne!(p.summary(), "in memory");
    }

    #[test]
    fn a_duckdb_profile_round_trips_through_toml() {
        for settings in [
            DuckDbSettings::new("/data/sales.duckdb"),
            DuckDbSettings::in_memory(),
        ] {
            let p = ConnectionProfile::duckdb("Sales", settings);
            let text = toml::to_string(&p).unwrap();
            assert!(text.contains("engine = \"duckdb\""), "{text}");
            assert_eq!(toml::from_str::<ConnectionProfile>(&text).unwrap(), p);
        }
        let text = toml::to_string(&DuckDbSettings::in_memory()).unwrap();
        assert_eq!(text, "open_mode = \"memory\"\n");
    }

    #[test]
    fn a_file_path_is_moved_whichever_embedded_engine_it_is() {
        let mut lite = ConnectionProfile::sqlite("l", SqliteSettings::new("/a"));
        let mut duck = ConnectionProfile::duckdb("d", DuckDbSettings::new("/a"));
        for p in [&mut lite, &mut duck] {
            p.set_file_path("/b".into());
            assert_eq!(p.file_path(), Some(Path::new("/b")));
        }
        assert_eq!(ConnectionProfile::new("server").file_path(), None);
    }
}
