//! Statements whose grammar is a structured head and a loose tail: `CREATE`, `ALTER`, `DROP`,
//! `TRUNCATE`, `COMMENT ON`, `GRANT`/`REVOKE`.
//!
//! The head records what the analysis and the guard rails need: the object kind words, a
//! `TARGET_REF` for every name the statement acts on, and for `CREATE TABLE` the column
//! definitions. The tail (options, actions, bodies) is kept losslessly, with its parentheses
//! checked, so a clause we do not model is never a false error.

use crate::keywords;
use crate::lexer::TokenKind;
use crate::parser::Parser;
use crate::syntax_kind::SyntaxKind::{self, *};

use super::expr::{expect_close, type_name};
use super::mysql_ddl;
use super::select::{column_list, name_token, query, starts_query};
use super::{at_any, skip_item, skip_tail, target_ref};

/// Words that may sit between `CREATE` and the object kind.
const CREATE_MODIFIERS: [&str; 15] = [
    "or",
    "replace",
    "temp",
    "temporary",
    "unlogged",
    "global",
    "local",
    "recursive",
    "materialized",
    "unique",
    "inverted",
    "vector",
    "constraint",
    "trusted",
    "procedural",
];

/// Object kinds whose name we record as a target.
const TARGETED: [&str; 15] = [
    "table",
    "view",
    "index",
    "sequence",
    "schema",
    "type",
    "domain",
    "function",
    "procedure",
    "trigger",
    "extension",
    "database",
    "role",
    "user",
    "changefeed",
];

fn at_if_not_exists(p: &mut Parser<'_>) {
    if p.at_keyword("if") && p.nth_is_keyword(1, "not") && p.nth_is_keyword(2, "exists") {
        p.bump();
        p.bump();
        p.bump();
    }
}

fn at_if_exists(p: &mut Parser<'_>) {
    if p.at_keyword("if") && p.nth_is_keyword(1, "exists") {
        p.bump();
        p.bump();
    }
}

/// `( … )` after a function or procedure name: its parameter types, kept loose.
pub(super) fn loose_parens(p: &mut Parser<'_>) {
    if p.at_symbol("(") {
        p.bump();
        loop {
            skip_item(p);
            if !p.eat_symbol(",") {
                break;
            }
        }
        expect_close(p);
    }
}

pub(super) fn create_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump(); // CREATE
    loop {
        if CREATE_MODIFIERS.iter().any(|k| p.at_keyword(k)) {
            p.bump();
        } else if !(p.mysql() && mysql_ddl::definer_and_options(p)) {
            break;
        }
    }
    let kind = if p.at(TokenKind::Word) {
        p.current_text().to_ascii_lowercase()
    } else {
        String::new()
    };
    if !TARGETED.contains(&kind.as_str()) && !(p.mysql() && kind == "event") {
        skip_tail(p, false);
        return CREATE_STMT;
    }
    p.bump();
    p.eat_keyword("concurrently");
    at_if_not_exists(p);
    let mut sqlite_trigger = false;
    match kind.as_str() {
        "trigger" if p.mysql() => mysql_ddl::trigger(p),
        "event" => mysql_ddl::event(p),
        "function" | "procedure" if p.mysql() => mysql_ddl::routine(p, kind == "function"),
        "user" if p.mysql() => {
            if !mysql_ddl::account(p) {
                p.error_expected("an account name");
            }
        }
        "index" => {
            if !p.at_keyword("on") {
                target_ref(p);
            }
            if p.eat_keyword("on") {
                p.eat_keyword("only");
                target_ref(p);
            }
        }
        "trigger" => {
            sqlite_trigger = true;
            target_ref(p);
            while !p.at_keyword("on") && !p.at_statement_end() {
                p.bump();
            }
            if p.eat_keyword("on") {
                target_ref(p);
            }
        }
        "changefeed" => {
            if p.eat_keyword("for") {
                p.eat_keyword("table");
                loop {
                    target_ref(p);
                    if !p.eat_symbol(",") {
                        break;
                    }
                }
            }
        }
        "function" | "procedure" => {
            target_ref(p);
            loose_parens(p);
        }
        "table" => {
            target_ref(p);
            if p.at_symbol("(") && !starts_query(p, 1) {
                table_elements(p);
            } else if p.at_keyword("as") {
                p.bump();
                if starts_query(p, 0) {
                    query(p, false);
                }
            }
        }
        "view" => {
            target_ref(p);
            if p.at_symbol("(") {
                column_list(p, false);
            }
            while !p.at_keyword("as") && !p.at_statement_end() {
                p.bump();
            }
            if p.eat_keyword("as") && starts_query(p, 0) {
                query(p, false);
            }
        }
        _ => {
            target_ref(p);
        }
    }
    skip_tail(p, sqlite_trigger && p.dialect() == crate::Dialect::Sqlite);
    CREATE_STMT
}

/// `( column_def | table_constraint, … )`
fn table_elements(p: &mut Parser<'_>) {
    p.bump(); // (
    if p.mysql() && p.at_symbol(")") {
        p.error_expected("a column or constraint");
    }
    if !p.at_symbol(")") {
        loop {
            table_element(p);
            if !p.eat_symbol(",") {
                break;
            }
        }
    }
    expect_close(p);
}

fn table_element(p: &mut Parser<'_>) {
    const CONSTRAINT_STARTS: [&str; 10] = [
        "constraint",
        "primary",
        "unique",
        "check",
        "foreign",
        "exclude",
        "like",
        "index",
        "inverted",
        "family",
    ];
    if at_any(p, &CONSTRAINT_STARTS) {
        let m = p.start();
        skip_item(p);
        m.complete(p, TABLE_CONSTRAINT);
        return;
    }
    let m = p.start();
    if !name_token(p) {
        p.error_expected("a column name");
    }
    // SQLite columns may have no type; constraint keywords are reserved, so they are not types.
    let has_type = p.at(TokenKind::QuotedIdent)
        || (p.at(TokenKind::Word) && !keywords::is_reserved(p.current_text()));
    if has_type {
        type_name(p);
    }
    skip_item(p);
    m.complete(p, COLUMN_DEF);
}

pub(super) fn alter_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump(); // ALTER
    p.eat_keyword("materialized");
    let kind = if p.at(TokenKind::Word) {
        p.current_text().to_ascii_lowercase()
    } else {
        String::new()
    };
    if !TARGETED.contains(&kind.as_str()) {
        skip_tail(p, false);
        return ALTER_STMT;
    }
    p.bump();
    at_if_exists(p);
    p.eat_keyword("only");
    if p.mysql() && kind == "user" {
        if !mysql_ddl::account(p) {
            p.error_expected("an account name");
        }
    } else {
        target_ref(p);
    }
    if matches!(kind.as_str(), "function" | "procedure") {
        loose_parens(p);
    } else if kind == "trigger" && p.eat_keyword("on") {
        target_ref(p);
    } else if p.mysql() && kind == "table" {
        mysql_ddl::alter_table_specs(p);
    }
    skip_tail(p, false);
    ALTER_STMT
}

pub(super) fn drop_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump(); // DROP
    p.eat_keyword("materialized");
    let kind = if p.at(TokenKind::Word) {
        p.current_text().to_ascii_lowercase()
    } else {
        String::new()
    };
    if !TARGETED.contains(&kind.as_str()) {
        skip_tail(p, false);
        return DROP_STMT;
    }
    p.bump();
    p.eat_keyword("concurrently");
    at_if_exists(p);
    loop {
        let named = if p.mysql() && kind == "user" {
            mysql_ddl::account(p) || {
                p.error_expected("an account name");
                false
            }
        } else {
            target_ref(p)
        };
        if !named {
            break;
        }
        if matches!(kind.as_str(), "function" | "procedure") {
            loose_parens(p);
        }
        if !p.eat_symbol(",") {
            break;
        }
    }
    if kind == "trigger" && p.eat_keyword("on") {
        target_ref(p);
    }
    skip_tail(p, false);
    DROP_STMT
}

pub(super) fn truncate_body(p: &mut Parser<'_>) -> SyntaxKind {
    p.bump();
    p.eat_keyword("table");
    p.eat_keyword("only");
    loop {
        if !target_ref(p) || !p.eat_symbol(",") {
            break;
        }
        p.eat_keyword("only");
    }
    skip_tail(p, false);
    TRUNCATE_STMT
}

pub(super) fn comment_body(p: &mut Parser<'_>) -> SyntaxKind {
    const KINDS: [&str; 22] = [
        "table",
        "view",
        "materialized",
        "foreign",
        "column",
        "index",
        "schema",
        "sequence",
        "type",
        "domain",
        "function",
        "procedure",
        "trigger",
        "extension",
        "database",
        "constraint",
        "role",
        "aggregate",
        "collation",
        "policy",
        "rule",
        "language",
    ];
    p.bump(); // COMMENT
    p.expect_keyword("on");
    while at_any(p, &KINDS) && matches!(p.nth(1), Some(TokenKind::Word | TokenKind::QuotedIdent)) {
        p.bump();
    }
    if target_ref(p) {
        loose_parens(p);
        if p.eat_keyword("on") {
            target_ref(p);
        }
    }
    skip_tail(p, false);
    COMMENT_STMT
}

pub(super) fn grant_body(p: &mut Parser<'_>) -> SyntaxKind {
    const KINDS: [&str; 10] = [
        "table",
        "sequence",
        "schema",
        "database",
        "function",
        "procedure",
        "domain",
        "type",
        "foreign",
        "language",
    ];
    p.bump(); // GRANT | REVOKE
    let mut seen_on = false;
    while !p.at_statement_end() {
        if !seen_on && p.at_keyword("on") {
            seen_on = true;
            p.bump();
            if p.at_keyword("all") {
                // `ALL TABLES IN SCHEMA s`: the schema is not a relation.
                continue;
            }
            while at_any(p, &KINDS)
                && matches!(p.nth(1), Some(TokenKind::Word | TokenKind::QuotedIdent))
            {
                p.bump();
            }
            loop {
                if !target_ref(p) {
                    break;
                }
                loose_parens(p);
                if !p.eat_symbol(",") {
                    break;
                }
            }
            continue;
        }
        if p.at_symbol("(") {
            // Column privileges: `SELECT (a, b) ON t`.
            loose_parens(p);
            continue;
        }
        p.bump();
    }
    GRANT_STMT
}
