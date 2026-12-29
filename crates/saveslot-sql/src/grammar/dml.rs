//! `INSERT`, `UPSERT` (CockroachDB), `REPLACE` (SQLite), `UPDATE`, `DELETE` and `MERGE`.
//!
//! Each `*_body` consumes the statement inside a node its caller opened, and returns the node's
//! kind. The caller is either a statement, a `WITH` in front of one, or a data-modifying CTE.

use crate::Dialect;
use crate::keywords;
use crate::lexer::TokenKind;
use crate::parser::Parser;
use crate::syntax_kind::SyntaxKind::{self, *};

use super::expr::{COMPARE, expect_close, expr, expr_bp, expr_list};
use super::select::{
    alias, column_list, from_clause, locking_clause, name_token, select_items, starts_query,
    table_ref, trailing_clauses,
};
use super::target_ref;

/// Is a data-modifying statement starting here? `UPSERT` and `REPLACE` exist only in some dialects.
pub(super) fn starts_dml(p: &Parser<'_>) -> bool {
    ["insert", "update", "delete", "merge"]
        .iter()
        .any(|k| p.at_keyword(k))
        || (p.dialect() == Dialect::CockroachDb && p.at_keyword("upsert"))
        || (p.dialect() == Dialect::Sqlite
            && p.at_keyword("replace")
            && p.nth_is_keyword(1, "into"))
        // `REPLACE(a, b, c)` is a function call, which cannot start a statement anyway.
        || (p.mysql() && p.at_keyword("replace") && !p.nth_is_symbol(1, "("))
}

pub(super) fn body(p: &mut Parser<'_>) -> SyntaxKind {
    if p.at_keyword("update") {
        update_body(p)
    } else if p.at_keyword("delete") {
        delete_body(p)
    } else if p.at_keyword("merge") {
        merge_body(p)
    } else {
        insert_body(p)
    }
}

/// SQLite's `INSERT OR REPLACE`, `UPDATE OR IGNORE`, …
fn sqlite_conflict_clause(p: &mut Parser<'_>) {
    if p.dialect() == Dialect::Sqlite && p.at_keyword("or") {
        p.bump();
        if p.at(TokenKind::Word) {
            p.bump();
        } else {
            p.error_expected("`ROLLBACK`, `ABORT`, `REPLACE`, `FAIL` or `IGNORE`");
        }
    }
}

/// An alias on an `UPDATE`/`DELETE`/`MERGE` target: `AS x`, or a bare name that is not the
/// keyword that follows (`SET` is not reserved, so it needs naming).
fn dml_alias(p: &mut Parser<'_>) {
    let bare_ok = p.at(TokenKind::QuotedIdent)
        || (p.at(TokenKind::Word) && keywords::is_name(p.current_text()) && !p.at_keyword("set"));
    if p.at_keyword("as") || bare_ok {
        alias(p, true);
    }
}

fn returning(p: &mut Parser<'_>) {
    // MySQL has no `RETURNING`; MariaDB has it for `INSERT`, `REPLACE` and `DELETE`.
    if p.at_keyword("returning") && (!p.mysql() || p.mariadb()) {
        let m = p.start();
        p.bump();
        select_items(p);
        m.complete(p, RETURNING_CLAUSE);
    }
}

fn where_clause(p: &mut Parser<'_>) {
    if !p.at_keyword("where") {
        return;
    }
    let m = p.start();
    p.bump();
    if p.at_keyword("current") && p.nth_is_keyword(1, "of") {
        p.bump();
        p.bump();
        if !name_token(p) {
            p.error_expected("a cursor name");
        }
    } else {
        expr(p);
    }
    m.complete(p, WHERE_CLAUSE);
}

fn insert_body(p: &mut Parser<'_>) -> SyntaxKind {
    if p.mysql() {
        return mysql_insert_body(p);
    }
    p.bump(); // INSERT | UPSERT | REPLACE
    sqlite_conflict_clause(p);
    p.expect_keyword("into");
    target_ref(p);
    if p.at_keyword("as") {
        alias(p, true);
    }
    if p.at_symbol("(") && !starts_query(p, 1) {
        column_list(p, false);
    }
    if p.eat_keyword("overriding") {
        if !p.eat_keyword("system") {
            p.expect_keyword("user");
        }
        p.expect_keyword("value");
    }
    if p.at_keyword("default") && p.nth_is_keyword(1, "values") {
        p.bump();
        p.bump();
    } else if starts_query(p, 0) {
        super::select::query(p, false);
    } else {
        p.error_expected("`VALUES`, a query or `DEFAULT VALUES`");
    }
    if p.at_keyword("on") && p.nth_is_keyword(1, "conflict") {
        on_conflict(p);
    }
    returning(p);
    INSERT_STMT
}

/// MySQL and MariaDB `INSERT` and `REPLACE`: modifiers, an optional `INTO`, a partition list, a
/// column list that may be empty, `SET a = 1, …` instead of `VALUES`, a row alias, and
/// `ON DUPLICATE KEY UPDATE`.
fn mysql_insert_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump(); // INSERT | REPLACE
    while ["low_priority", "delayed", "high_priority", "ignore"]
        .iter()
        .any(|k| p.at_keyword(k))
    {
        p.bump();
    }
    p.eat_keyword("into");
    target_ref(p);
    if p.at_keyword("partition") && p.nth_is_symbol(1, "(") {
        p.bump();
        column_list(p, false);
    }
    if p.at_symbol("(") && p.nth_is_symbol(1, ")") {
        p.bump();
        p.bump();
    } else if p.at_symbol("(") && !starts_query(p, 1) {
        column_list(p, false);
    }
    if p.at_keyword("set") {
        set_clause(p);
    } else if p.at_keyword("value") {
        super::select::values_clause(p);
    } else if starts_query(p, 0) {
        super::select::query(p, false);
    } else {
        p.error_expected("`VALUES`, `SET` or a query");
    }
    // A row alias (`… AS new (x, y)`) names the inserted values in `ON DUPLICATE KEY UPDATE`.
    if p.at_keyword("as") {
        alias(p, true);
        if p.at_symbol("(") {
            column_list(p, false);
        }
    }
    if p.at_keyword("on") && p.nth_is_keyword(1, "duplicate") {
        let m = p.start();
        p.bump();
        p.bump();
        p.expect_keyword("key");
        p.expect_keyword("update");
        let s = p.start();
        set_items(p);
        s.complete(p, SET_CLAUSE);
        m.complete(p, ON_CONFLICT_CLAUSE);
    }
    returning(p);
    INSERT_STMT
}

fn on_conflict(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump();
    p.bump();
    if p.at_symbol("(") {
        p.bump();
        loop {
            expr(p);
            // Operator class, `ASC`, `DESC`, … after the expression.
            while !p.at_symbol(",") && !p.at_symbol(")") && !p.at_statement_end() {
                p.bump();
            }
            if !p.eat_symbol(",") {
                break;
            }
        }
        expect_close(p);
        where_clause(p);
    } else if p.at_keyword("on") && p.nth_is_keyword(1, "constraint") {
        p.bump();
        p.bump();
        if !name_token(p) {
            p.error_expected("a constraint name");
        }
    }
    p.expect_keyword("do");
    if p.eat_keyword("nothing") {
    } else if p.eat_keyword("update") {
        set_clause(p);
        where_clause(p);
    } else if p.dialect() == Dialect::Postgres && p.eat_keyword("select") {
        // PostgreSQL 19: `RETURNING` gives the row that was there.
        if p.at_keyword("for") {
            locking_clause(p);
        }
        where_clause(p);
    } else {
        p.error_expected("`NOTHING` or `UPDATE`");
    }
    m.complete(p, ON_CONFLICT_CLAUSE);
}

/// `SET col = expr, (a, b) = (1, 2), …`
fn set_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.expect_keyword("set");
    set_items(p);
    m.complete(p, SET_CLAUSE);
}

/// `col = expr, …` after `SET` (or `ON DUPLICATE KEY UPDATE`).
fn set_items(p: &mut Parser<'_>) {
    loop {
        let item = p.start();
        // Stops before `=`, so `a = 1` is a target and a value, not a comparison.
        expr_bp(p, COMPARE + 1);
        if p.expect_symbol("=") {
            expr(p);
        }
        item.complete(p, SET_ITEM);
        if !p.eat_symbol(",") {
            break;
        }
    }
}

/// Does a MySQL `UPDATE` name several tables (`t1, t2` or a join) before its `SET`?
fn mysql_multi_table(p: &Parser<'_>) -> bool {
    let mut depth = 0usize;
    for n in 0..256 {
        match p.nth(n) {
            None | Some(TokenKind::Semicolon | TokenKind::MetaCommand) => return false,
            Some(TokenKind::Punct) => match p.nth_text(n) {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                "," if depth == 0 => return true,
                _ => {}
            },
            Some(TokenKind::Word) if depth == 0 => {
                if p.nth_is_keyword(n, "set") {
                    return false;
                }
                if ["join", "straight_join"]
                    .iter()
                    .any(|k| p.nth_is_keyword(n, k))
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn update_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    sqlite_conflict_clause(p);
    if p.mysql() {
        while p.at_keyword("low_priority") || p.at_keyword("ignore") {
            p.bump();
        }
    }
    p.eat_keyword("only");
    if p.mysql() && mysql_multi_table(p) {
        loop {
            table_ref(p);
            if !p.eat_symbol(",") {
                break;
            }
        }
    } else {
        target_ref(p);
        dml_alias(p);
    }
    set_clause(p);
    if p.at_keyword("from") {
        from_clause(p);
    }
    where_clause(p);
    trailing_clauses(p);
    returning(p);
    UPDATE_STMT
}

/// MySQL's `DELETE t1[, t2] FROM table_references [WHERE …]`.
fn mysql_delete_from_refs(p: &mut Parser<'_>) -> SyntaxKind {
    loop {
        target_ref(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
    p.expect_keyword("from");
    loop {
        table_ref(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
    where_clause(p);
    trailing_clauses(p);
    DELETE_STMT
}

fn delete_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    if p.mysql() {
        while ["low_priority", "quick", "ignore"]
            .iter()
            .any(|k| p.at_keyword(k))
        {
            p.bump();
        }
        if !p.at_keyword("from") {
            return mysql_delete_from_refs(p);
        }
    }
    p.expect_keyword("from");
    p.eat_keyword("only");
    target_ref(p);
    if p.mysql() {
        if p.at_keyword("partition") && p.nth_is_symbol(1, "(") {
            p.bump();
            column_list(p, false);
        }
        // `DELETE FROM t1, t2 USING …` names the tables to delete from.
        while p.eat_symbol(",") {
            target_ref(p);
        }
    }
    dml_alias(p);
    if p.at_keyword("using") {
        let m = p.start();
        p.bump();
        loop {
            table_ref(p);
            if !p.eat_symbol(",") {
                break;
            }
        }
        m.complete(p, USING_CLAUSE);
    }
    where_clause(p);
    trailing_clauses(p);
    returning(p);
    DELETE_STMT
}

fn merge_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    p.expect_keyword("into");
    p.eat_keyword("only");
    target_ref(p);
    dml_alias(p);
    p.expect_keyword("using");
    table_ref(p);
    p.expect_keyword("on");
    expr(p);
    if !p.at_keyword("when") {
        p.error_expected("`WHEN`");
    }
    while p.at_keyword("when") {
        merge_when(p);
    }
    returning(p);
    MERGE_STMT
}

fn merge_when(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // WHEN
    p.eat_keyword("not");
    p.expect_keyword("matched");
    if p.eat_keyword("by") && !p.eat_keyword("source") {
        p.expect_keyword("target");
    }
    if p.eat_keyword("and") {
        expr(p);
    }
    p.expect_keyword("then");
    if p.eat_keyword("update") {
        set_clause(p);
    } else if p.eat_keyword("delete") {
    } else if p.eat_keyword("insert") {
        if p.at_symbol("(") {
            column_list(p, false);
        }
        if p.eat_keyword("overriding") {
            if !p.eat_keyword("system") {
                p.expect_keyword("user");
            }
            p.expect_keyword("value");
        }
        if p.at_keyword("default") && p.nth_is_keyword(1, "values") {
            p.bump();
            p.bump();
        } else if p.expect_keyword("values") && p.expect_symbol("(") {
            expr_list(p);
            expect_close(p);
        }
    } else if p.eat_keyword("do") {
        p.expect_keyword("nothing");
    } else {
        p.error_expected("`UPDATE`, `DELETE`, `INSERT` or `DO NOTHING`");
    }
    m.complete(p, MERGE_WHEN);
}
