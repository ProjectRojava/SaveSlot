//! Where a MySQL or MariaDB statement ends (16f, ADR-084): under every `sql_mode` that changes
//! what a quote means, with `DELIMITER`, and around compound statements (`BEGIN … END` and the
//! blocks inside it).

use saveslot_sql::{Dialect, MySqlSyntax, split_dialect, split_dialect_from};

fn syntax(ansi_quotes: bool, no_backslash_escapes: bool) -> Dialect {
    Dialect::MySql(MySqlSyntax {
        ansi_quotes,
        no_backslash_escapes,
        ..Default::default()
    })
}

fn default_mode() -> Dialect {
    syntax(false, false)
}

/// The statements (not client commands) of `sql`.
fn statements(sql: &str, dialect: Dialect) -> Vec<String> {
    split_dialect(sql, dialect)
        .iter()
        .filter(|s| !s.is_meta)
        .map(|s| s.text(sql).to_owned())
        .collect()
}

/// A statement that is one statement under every mode that reads its quotes the same way.
const PIECES: [(&str, [usize; 4]); 7] = [
    // (text, statements under: default, ANSI_QUOTES, NO_BACKSLASH_ESCAPES, both)
    (r"select 'a\'; b'", [1, 1, 2, 2]),
    (r#"select 1 as "x;y""#, [1, 1, 1, 1]),
    ("select 1 as `a;b`", [1, 1, 1, 1]),
    ("select 1 # c;\n, 2", [1, 1, 1, 1]),
    ("select 1 -- c;\n, 2", [1, 1, 1, 1]),
    ("select 1 --c; select 2", [2, 2, 2, 2]),
    (r#"select "a\";b""#, [1, 2, 2, 2]),
];

/// The modes in the order `PIECES` lists them.
fn modes() -> [Dialect; 4] {
    [
        syntax(false, false),
        syntax(true, false),
        syntax(false, true),
        syntax(true, true),
    ]
}

#[test]
fn the_sql_mode_matrix_decides_where_quotes_and_comments_end() {
    for (text, counts) in PIECES {
        for (mode, want) in modes().into_iter().zip(counts) {
            assert_eq!(
                statements(text, mode).len(),
                want,
                "{text:?} under {mode:?}"
            );
        }
    }
}

#[test]
fn delimiter_dollar_makes_a_routine_body_one_statement() {
    let sql = "DELIMITER $$\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND$$\nDELIMITER ;\nSELECT 3;\n";
    let spans = split_dialect(sql, default_mode());
    let kinds: Vec<(bool, &str)> = spans.iter().map(|s| (s.is_meta, s.text(sql))).collect();
    assert_eq!(
        kinds,
        [
            (true, "DELIMITER $$"),
            (
                false,
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND"
            ),
            (true, "DELIMITER ;"),
            (false, "SELECT 3"),
        ]
    );
    assert_eq!(spans[0].delimiter.as_deref(), Some("$$"));
    assert_eq!(spans[2].delimiter.as_deref(), Some(";"));
    assert_eq!(spans[1].delimiter, None);
}

#[test]
fn delimiter_restores_with_semicolon() {
    let sql = "delimiter //\nselect 1; select 2//\ndelimiter ;\nselect 3; select 4";
    assert_eq!(
        statements(sql, default_mode()),
        ["select 1; select 2", "select 3", "select 4"]
    );
    // `;;` is a delimiter too, and a lone `;` inside it is just text.
    let sql = "delimiter ;;\nselect 1; select 2;;\nselect 3;;";
    assert_eq!(
        statements(sql, default_mode()),
        ["select 1; select 2", "select 3"]
    );
}

#[test]
fn delimiter_text_inside_a_string_or_comment_does_not_end_a_statement() {
    let sql = "delimiter $$\nselect '$$', /* $$ */ 1 -- $$\n$$\nselect 2$$";
    assert_eq!(
        statements(sql, default_mode()),
        ["select '$$', /* $$ */ 1", "select 2"],
        "a trailing comment is not part of the statement"
    );
}

#[test]
fn delimiter_is_a_command_only_at_the_start_of_a_line_and_of_a_statement() {
    // After other text on the line, or in the middle of a statement, it is just a word.
    let sql = "select 1; delimiter $$ select 2; select 3";
    assert_eq!(
        statements(sql, default_mode()),
        ["select 1", "delimiter $$ select 2", "select 3"]
    );
    let sql = "select 1\ndelimiter $$\n; select 3";
    assert_eq!(
        statements(sql, default_mode()),
        ["select 1\ndelimiter $$", "select 3"]
    );
    // PostgreSQL has no such command.
    let pg = split_dialect("delimiter $$\nselect 1; select 2", Dialect::Postgres);
    assert!(pg.iter().all(|s| !s.is_meta && s.delimiter.is_none()));
}

#[test]
fn a_chunk_can_start_inside_a_delimiter() {
    let sql =
        "create trigger t before insert on x for each row begin set new.a = 1; end$$\nselect 2$$";
    let spans = split_dialect_from(sql, default_mode(), Some("$$"));
    let t: Vec<&str> = spans.iter().map(|s| s.text(sql)).collect();
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].ends_with("end"));
    assert_eq!(t[1], "select 2");
}

#[test]
fn compound_blocks_nest() {
    let trigger = "CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW\nBEGIN\n  DECLARE n INT DEFAULT 0;\n  IF NEW.a < 0 THEN\n    SET NEW.a = 0;\n  ELSEIF NEW.a > 9 THEN\n    SET NEW.a = 9;\n  END IF;\n  CASE NEW.b\n    WHEN 1 THEN SET n = 1;\n    ELSE SET n = 2;\n  END CASE;\n  WHILE n < 3 DO\n    SET n = n + 1;\n  END WHILE;\n  lp: LOOP\n    SET n = n + 1;\n    IF n > 5 THEN LEAVE lp; END IF;\n  END LOOP lp;\n  REPEAT\n    SET n = n - 1;\n  UNTIL n < 2 END REPEAT;\n  SET NEW.c = CASE WHEN n > 1 THEN 'a' ELSE 'b' END;\n  SELECT IF(n > 1, 1, 2) INTO @r;\nEND";
    let sql = format!("{trigger};\nSELECT 2");
    let t = statements(&sql, default_mode());
    assert_eq!(t.len(), 2, "{t:?}");
    assert_eq!(t[0], trigger);
    assert_eq!(t[1], "SELECT 2");
}

#[test]
fn nested_begin_blocks_and_a_label_after_end() {
    let proc = "CREATE PROCEDURE p()\nouter_block: BEGIN\n  BEGIN\n    SELECT 1;\n  END;\n  SELECT 2;\nEND outer_block";
    let t = statements(&format!("{proc}; SELECT 3"), default_mode());
    assert_eq!(t, [proc, "SELECT 3"]);
}

#[test]
fn a_function_with_a_single_statement_body_ends_at_its_semicolon() {
    let sql = "CREATE FUNCTION f(a INT) RETURNS INT DETERMINISTIC RETURN a + 1; SELECT f(1)";
    assert_eq!(statements(sql, default_mode()).len(), 2);
    // A single compound statement as the whole body, without BEGIN.
    let sql = "CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW IF NEW.a < 0 THEN SET NEW.a = 0; END IF; SELECT 2";
    let t = statements(sql, default_mode());
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].ends_with("END IF"));
}

#[test]
fn transaction_statements_and_plain_begin_are_not_blocks() {
    let sql = "BEGIN; SELECT 1; COMMIT; START TRANSACTION; SELECT 2; BEGIN WORK; ROLLBACK";
    assert_eq!(statements(sql, default_mode()).len(), 7);
    // `BEGIN` or `END` as a column or a word outside a routine opens nothing.
    let sql = "SELECT begin, end FROM t; SELECT 2";
    assert_eq!(statements(sql, default_mode()).len(), 2);
    // Inside a routine, a string function or an IF() call is not a block.
    let sql = "CREATE PROCEDURE p() BEGIN SELECT REPEAT('a', 3), IF(1, 2, 3), CASE WHEN 1 THEN 2 END; END; SELECT 9";
    assert_eq!(statements(sql, default_mode()).len(), 2);
}

#[test]
fn mariadb_compound_statements_run_as_one() {
    let mariadb = Dialect::MySql(MySqlSyntax {
        mariadb: true,
        ..Default::default()
    });
    let sql = "BEGIN NOT ATOMIC DECLARE n INT DEFAULT 0; WHILE n < 3 DO SET n = n + 1; END WHILE; SELECT n; END; SELECT 2";
    let t = statements(sql, mariadb);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].ends_with("END"));
}

#[test]
fn an_unterminated_begin_runs_to_the_end_of_the_input() {
    let sql = "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; SELECT 3";
    let t = statements(sql, default_mode());
    assert_eq!(t, [sql]);
    let parse = saveslot_sql::parse(sql, default_mode());
    assert!(
        parse.errors().iter().any(|e| e.message.contains("`END`")),
        "{:?}",
        parse.errors()
    );
    // A trailing statement after a closed block is not swallowed.
    let t = statements(
        "CREATE PROCEDURE p() BEGIN SELECT 1; END; SELECT 2",
        default_mode(),
    );
    assert_eq!(t.len(), 2);
}

#[test]
fn postgres_framing_is_unchanged() {
    let sql = "create function f() returns int language sql begin atomic select 1; select 2; end; select 3";
    assert_eq!(split_dialect(sql, Dialect::Postgres).len(), 2);
    let sql = "create procedure p() begin select 1; select 2; end; select 3";
    assert_eq!(
        split_dialect(sql, Dialect::Postgres).len(),
        4,
        "no compound blocks outside MySQL"
    );
}
