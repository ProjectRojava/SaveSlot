//! MySQL and MariaDB `CREATE` forms with a grammar of their own: routines, triggers, events and
//! accounts, and the checks on `ALTER TABLE` that a loose tail would miss. Bodies stay loose: the
//! framing (`grammar::compound_tail`) decides where they end, and nothing reads inside them yet.

use crate::lexer::TokenKind;
use crate::parser::Parser;

use super::{skip_item, target_ref};

/// `DEFINER = account`, `ALGORITHM = x` and `SQL SECURITY x` between `CREATE` and the object kind.
/// Returns whether anything was consumed.
pub(super) fn definer_and_options(p: &mut Parser<'_>) -> bool {
    let mut any = false;
    loop {
        if p.at_keyword("definer") && p.nth_is_symbol(1, "=") {
            p.bump();
            p.bump();
            if !account(p) {
                p.error_expected("an account after `DEFINER =`");
            }
        } else if (p.at_keyword("algorithm") && p.nth_is_symbol(1, "="))
            || (p.at_keyword("sql") && p.nth_is_keyword(1, "security"))
        {
            p.bump();
            p.bump();
            if p.at(TokenKind::Word) {
                p.bump();
            }
        } else {
            return any;
        }
        any = true;
    }
}

/// `'user'@'host'`, `user@host`, `` `user`@`host` ``, `user`, or `CURRENT_USER[()]`.
pub(super) fn account(p: &mut Parser<'_>) -> bool {
    if p.at_keyword("current_user") {
        p.bump();
        if p.at_symbol("(") && p.nth_is_symbol(1, ")") {
            p.bump();
            p.bump();
        }
        return true;
    }
    if !matches!(
        p.current(),
        Some(TokenKind::String | TokenKind::QuotedIdent | TokenKind::Word)
    ) {
        return false;
    }
    p.bump();
    // The lexer reads `@'host'` as one user-variable token.
    if p.at(TokenKind::UserVariable) {
        p.bump();
    }
    true
}

/// After the kind word of `CREATE FUNCTION|PROCEDURE`: `name (params) [RETURNS type] …`.
pub(super) fn routine(p: &mut Parser<'_>, function: bool) {
    target_ref(p);
    if p.at_symbol("(") {
        super::ddl::loose_parens(p);
    } else {
        p.error_expected("`(` after the routine name");
    }
    if function {
        if !p.eat_keyword("returns") {
            p.error_expected("`RETURNS`");
        } else if p.at_statement_end() {
            p.error_expected("a return type");
        }
    }
    if p.at_statement_end() {
        p.error_expected("a routine body");
    }
}

/// After `CREATE TRIGGER`: `name BEFORE|AFTER INSERT|UPDATE|DELETE ON table FOR EACH ROW
/// [FOLLOWS|PRECEDES other] body`.
pub(super) fn trigger(p: &mut Parser<'_>) {
    target_ref(p);
    if !p.eat_keyword("before") {
        p.expect_keyword("after");
    }
    if !p.eat_keyword("insert") && !p.eat_keyword("update") {
        p.expect_keyword("delete");
    }
    p.expect_keyword("on");
    target_ref(p);
    p.expect_keyword("for");
    p.expect_keyword("each");
    p.expect_keyword("row");
    if (p.at_keyword("follows") || p.at_keyword("precedes")) && !p.at_statement_end() {
        p.bump();
        target_ref(p);
    }
    if p.at_statement_end() {
        p.error_expected("a trigger body");
    }
}

/// After `CREATE EVENT`: `name ON SCHEDULE … [ON COMPLETION …] [ENABLE|DISABLE] DO body`.
pub(super) fn event(p: &mut Parser<'_>) {
    target_ref(p);
    p.expect_keyword("on");
    p.expect_keyword("schedule");
    while !p.at_keyword("do") && !p.at_statement_end() {
        p.bump();
    }
    if p.expect_keyword("do") && p.at_statement_end() {
        p.error_expected("an event body");
    }
}

/// `ALTER TABLE t spec[, spec …]`: every specification needs more than its first word.
pub(super) fn alter_table_specs(p: &mut Parser<'_>) {
    if p.at_statement_end() {
        p.error_expected("a change to make");
        return;
    }
    loop {
        let first = p.current_text().to_ascii_lowercase();
        let start = p.position();
        skip_item(p);
        let bare = p.position() == start + 1;
        if bare
            && [
                "add",
                "drop",
                "modify",
                "change",
                "alter",
                "rename",
                "convert",
                "order",
                "partition",
            ]
            .contains(&first.as_str())
        {
            p.error(format!("expected what to `{}`", first.to_ascii_uppercase()));
        }
        if !p.eat_symbol(",") {
            break;
        }
    }
}
