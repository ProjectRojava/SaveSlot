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
    alias, column_list, from_clause, name_token, select_items, starts_query, table_ref,
    trailing_clauses,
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
    if p.at_keyword("returning") {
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
    } else {
        p.error_expected("`NOTHING` or `UPDATE`");
    }
    m.complete(p, ON_CONFLICT_CLAUSE);
}

/// `SET col = expr, (a, b) = (1, 2), …`
fn set_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.expect_keyword("set");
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
    m.complete(p, SET_CLAUSE);
}

fn update_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    sqlite_conflict_clause(p);
    p.eat_keyword("only");
    target_ref(p);
    dml_alias(p);
    set_clause(p);
    if p.at_keyword("from") {
        from_clause(p);
    }
    where_clause(p);
    trailing_clauses(p);
    returning(p);
    UPDATE_STMT
}

fn delete_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    p.expect_keyword("from");
    p.eat_keyword("only");
    target_ref(p);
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
