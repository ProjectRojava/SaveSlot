//! Expressions: a Pratt parser with PostgreSQL's operator precedence, plus the atoms (names,
//! literals, calls, `CASE`, `CAST`, `ARRAY`, `ROW`, subqueries) and type names.

use crate::Dialect;
use crate::keywords;
use crate::lexer::TokenKind;
use crate::parser::{CompletedMarker, MAX_CHAIN, Parser};
use crate::syntax_kind::SyntaxKind::*;

use super::{select, skip_item};

// Binding powers, lowest to highest (PostgreSQL docs, "Operator Precedence"). A left-associative
// operator with power `n` parses its right side with `n + 1`.
const OR: u8 = 2;
const AND: u8 = 4;
const NOT_RIGHT: u8 = 6;
const IS: u8 = 8;
pub(super) const COMPARE: u8 = 10;
const PREDICATE: u8 = 12; // BETWEEN, IN, LIKE, ILIKE, SIMILAR TO
pub(super) const OTHER_OP: u8 = 14;
const ADD: u8 = 16;
const MUL: u8 = 18;
const EXP: u8 = 20;
const AT_TIME_ZONE: u8 = 22;
const COLLATE: u8 = 24;
const UNARY_RIGHT: u8 = 26;
const CAST: u8 = 28;
const FIELD: u8 = 30;

enum Infix {
    Binary,
    OperatorCall,
    Is,
    PostfixNull,
    Between(bool),
    In(bool),
    Like(bool),
    AtTimeZone,
    Collate,
    Cast,
    Subscript,
    Field,
}

pub(super) fn expr(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    expr_bp(p, 0)
}

pub(super) fn expr_bp(p: &mut Parser<'_>, min_bp: u8) -> Option<CompletedMarker> {
    if !p.enter() {
        super::recover_to_statement_end(p);
        return None;
    }
    let r = expr_inner(p, min_bp);
    p.leave();
    r
}

fn expr_inner(p: &mut Parser<'_>, min_bp: u8) -> Option<CompletedMarker> {
    let mut lhs = atom(p)?;
    let mut chain = 0;
    while let Some((bp, kind)) = infix(p) {
        if bp < min_bp {
            break;
        }
        chain += 1;
        if chain > MAX_CHAIN {
            p.error("expression is too long");
            super::recover_to_statement_end(p);
            break;
        }
        lhs = match kind {
            Infix::Binary => {
                let m = lhs.precede(p);
                p.bump();
                expr_bp(p, bp + 1);
                m.complete(p, BIN_EXPR)
            }
            Infix::OperatorCall => {
                let m = lhs.precede(p);
                p.bump(); // OPERATOR
                p.bump(); // (
                while !p.at_statement_end() && !p.at_symbol(")") {
                    p.bump();
                }
                p.expect_symbol(")");
                expr_bp(p, bp + 1);
                m.complete(p, BIN_EXPR)
            }
            Infix::Is => is_expr(p, lhs),
            Infix::PostfixNull => {
                let m = lhs.precede(p);
                p.bump();
                m.complete(p, POSTFIX_EXPR)
            }
            Infix::Between(negated) => {
                let m = lhs.precede(p);
                eat_not(p, negated);
                p.bump(); // BETWEEN
                if !p.eat_keyword("symmetric") {
                    p.eat_keyword("asymmetric");
                }
                expr_bp(p, PREDICATE + 1);
                p.expect_keyword("and");
                expr_bp(p, PREDICATE + 1);
                m.complete(p, BETWEEN_EXPR)
            }
            Infix::In(negated) => {
                let m = lhs.precede(p);
                eat_not(p, negated);
                p.bump(); // IN
                if p.at_symbol("(") {
                    in_list(p);
                } else {
                    p.error_expected("`(`");
                }
                m.complete(p, IN_EXPR)
            }
            Infix::Like(negated) => {
                let m = lhs.precede(p);
                eat_not(p, negated);
                if p.eat_keyword("similar") {
                    p.expect_keyword("to");
                } else {
                    p.bump(); // LIKE | ILIKE
                }
                expr_bp(p, PREDICATE + 1);
                if p.eat_keyword("escape") {
                    expr_bp(p, PREDICATE + 1);
                }
                m.complete(p, LIKE_EXPR)
            }
            Infix::AtTimeZone => {
                let m = lhs.precede(p);
                p.bump(); // AT
                p.bump(); // TIME
                p.bump(); // ZONE
                expr_bp(p, bp + 1);
                m.complete(p, AT_TIME_ZONE_EXPR)
            }
            Infix::Collate => {
                let m = lhs.precede(p);
                p.bump();
                name_path(p, "a collation name");
                m.complete(p, COLLATE_EXPR)
            }
            Infix::Cast => {
                let m = lhs.precede(p);
                p.bump();
                type_name(p);
                m.complete(p, TYPE_CAST)
            }
            Infix::Subscript => {
                let m = lhs.precede(p);
                p.bump();
                if !p.at_symbol(":") && !p.at_symbol("]") {
                    expr(p);
                }
                if p.eat_symbol(":") && !p.at_symbol("]") {
                    expr(p);
                }
                p.expect_symbol("]");
                m.complete(p, INDEX_EXPR)
            }
            Infix::Field => {
                let m = lhs.precede(p);
                p.bump();
                field_name(p);
                m.complete(p, FIELD_EXPR)
            }
        };
    }
    Some(lhs)
}

fn eat_not(p: &mut Parser<'_>, negated: bool) {
    if negated {
        p.bump();
    }
}

/// What infix or postfix construct starts at the current token, with its binding power.
fn infix(p: &Parser<'_>) -> Option<(u8, Infix)> {
    match p.current()? {
        TokenKind::Operator => {
            let bp = match p.current_text() {
                "=" | "<" | ">" | "<=" | ">=" | "<>" | "!=" => COMPARE,
                "+" | "-" => ADD,
                "*" | "/" | "%" => MUL,
                "^" => EXP,
                _ => OTHER_OP,
            };
            Some((bp, Infix::Binary))
        }
        TokenKind::Punct => match p.current_text() {
            ":=" if p.mysql() => Some((1, Infix::Binary)),
            "::" | ":::" => Some((CAST, Infix::Cast)),
            "[" => Some((CAST, Infix::Subscript)),
            "." => Some((FIELD, Infix::Field)),
            _ => None,
        },
        TokenKind::Word => {
            let w = p.current_text().to_ascii_lowercase();
            match w.as_str() {
                "or" => Some((OR, Infix::Binary)),
                "and" => Some((AND, Infix::Binary)),
                "is" => Some((IS, Infix::Is)),
                "isnull" | "notnull" => Some((IS, Infix::PostfixNull)),
                "between" => Some((PREDICATE, Infix::Between(false))),
                "in" => Some((PREDICATE, Infix::In(false))),
                "like" | "ilike" => Some((PREDICATE, Infix::Like(false))),
                "glob" | "regexp" | "match" if p.dialect() == Dialect::Sqlite => {
                    Some((PREDICATE, Infix::Like(false)))
                }
                "similar" if p.nth_is_keyword(1, "to") => Some((PREDICATE, Infix::Like(false))),
                "regexp" | "rlike" if p.mysql() => Some((PREDICATE, Infix::Like(false))),
                "div" | "mod" if p.mysql() => Some((MUL, Infix::Binary)),
                // `XOR` binds between `OR` and `AND`.
                "xor" if p.mysql() => Some((3, Infix::Binary)),
                "not" => {
                    let negated = |kw: &str| p.nth_is_keyword(1, kw);
                    if negated("between") {
                        Some((PREDICATE, Infix::Between(true)))
                    } else if negated("in") {
                        Some((PREDICATE, Infix::In(true)))
                    } else if negated("like")
                        || negated("ilike")
                        || negated("similar")
                        || (p.dialect() == Dialect::Sqlite
                            && (negated("glob") || negated("regexp") || negated("match")))
                        || (p.mysql() && (negated("regexp") || negated("rlike")))
                    {
                        Some((PREDICATE, Infix::Like(true)))
                    } else {
                        None
                    }
                }
                "at" if p.nth_is_keyword(1, "time") && p.nth_is_keyword(2, "zone") => {
                    Some((AT_TIME_ZONE, Infix::AtTimeZone))
                }
                "collate" => Some((COLLATE, Infix::Collate)),
                "operator" if p.nth_is_symbol(1, "(") => Some((OTHER_OP, Infix::OperatorCall)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_expr(p: &mut Parser<'_>, lhs: CompletedMarker) -> CompletedMarker {
    let m = lhs.precede(p);
    p.bump(); // IS
    p.eat_keyword("not");
    if p.eat_keyword("distinct") {
        p.expect_keyword("from");
        expr_bp(p, COMPARE + 1);
    } else if (p.at(TokenKind::Word) && !keywords::is_reserved(p.current_text()))
        || p.at_keyword("null")
        || p.at_keyword("true")
        || p.at_keyword("false")
    {
        // NULL, TRUE, FALSE, UNKNOWN, DOCUMENT, NORMALIZED, JSON …
        p.bump();
    } else {
        p.error_expected("`NULL`, `TRUE`, `FALSE`, `UNKNOWN` or `DISTINCT FROM`");
    }
    m.complete(p, IS_EXPR)
}

/// `( expr, … )` or `( query )` after `IN`.
fn in_list(p: &mut Parser<'_>) {
    if select::starts_query(p, 1) {
        let m = p.start();
        p.bump(); // (
        select::query(p, false);
        expect_close(p);
        m.complete(p, SUBQUERY_EXPR);
    } else {
        let m = p.start();
        p.bump(); // (
        expr_list(p);
        expect_close(p);
        m.complete(p, PAREN_EXPR);
    }
}

/// Comma-separated expressions; stops at the first missing one.
pub(super) fn expr_list(p: &mut Parser<'_>) {
    loop {
        expr(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
}

/// Consume `)`. If something else is there, report it, keep the skipped tokens in an `ERROR` node
/// and stop at the matching `)` or the end of the statement.
pub(super) fn expect_close(p: &mut Parser<'_>) {
    if p.eat_symbol(")") {
        return;
    }
    p.error_expected("`)`");
    if p.at_statement_end() {
        return;
    }
    let m = p.start();
    let mut nested = 0usize;
    while !p.at_statement_end() {
        if p.at_symbol(")") {
            if nested == 0 {
                break;
            }
            nested -= 1;
        } else if p.at_symbol("(") {
            nested += 1;
        }
        p.bump();
    }
    m.complete(p, ERROR);
    p.eat_symbol(")");
}

fn atom(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    match p.current() {
        Some(TokenKind::Number | TokenKind::String | TokenKind::DollarString) => {
            let m = p.start();
            p.bump();
            Some(m.complete(p, LITERAL))
        }
        Some(TokenKind::Param) => {
            let m = p.start();
            p.bump();
            Some(m.complete(p, PARAM_REF))
        }
        Some(TokenKind::UserVariable) => {
            let m = p.start();
            p.bump();
            Some(m.complete(p, VARIABLE_REF))
        }
        Some(TokenKind::Operator) => {
            let m = p.start();
            if p.current_text() == "*" {
                p.bump();
                return Some(m.complete(p, STAR_EXPR));
            }
            p.bump();
            expr_bp(p, UNARY_RIGHT);
            Some(m.complete(p, PREFIX_EXPR))
        }
        Some(TokenKind::Punct) if p.at_symbol("(") => Some(paren(p)),
        Some(TokenKind::QuotedIdent) => Some(name_expr(p)),
        Some(TokenKind::Word) => word_atom(p),
        _ => {
            p.error_expected("an expression");
            None
        }
    }
}

fn word_atom(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let w = p.current_text().to_ascii_lowercase();
    let call = p.nth_is_symbol(1, "(");
    match w.as_str() {
        "not" => {
            let m = p.start();
            p.bump();
            expr_bp(p, NOT_RIGHT);
            Some(m.complete(p, PREFIX_EXPR))
        }
        "null" | "true" | "false" | "default" => {
            let m = p.start();
            p.bump();
            Some(m.complete(p, LITERAL))
        }
        "next" | "previous"
            if p.mariadb() && p.nth_is_keyword(1, "value") && p.nth_is_keyword(2, "for") =>
        {
            let m = p.start();
            p.bump();
            p.bump();
            p.bump();
            name_path(p, "a sequence name");
            Some(m.complete(p, FUNC_CALL))
        }
        "case" => Some(case_expr(p)),
        "cast" if call => Some(cast_expr(p)),
        "convert" if call && p.mysql() => Some(mysql_convert(p)),
        "interval" if !call && p.mysql() => Some(mysql_interval(p)),
        "match" if call && p.mysql() => Some(mysql_match(p)),
        "array" => Some(array_expr(p)),
        "row" if call => {
            let m = p.start();
            p.bump();
            p.bump();
            if !p.at_symbol(")") {
                expr_list(p);
            }
            expect_close(p);
            Some(m.complete(p, ROW_EXPR))
        }
        "exists" if call => {
            let m = p.start();
            p.bump();
            p.bump();
            select::query(p, false);
            expect_close(p);
            Some(m.complete(p, EXISTS_EXPR))
        }
        "any" | "some" | "all" if call => {
            let m = p.start();
            p.bump();
            if select::starts_query(p, 1) {
                p.bump();
                select::query(p, false);
                expect_close(p);
            } else {
                p.bump();
                expr(p);
                expect_close(p);
            }
            Some(m.complete(p, ANY_EXPR))
        }
        _ if keywords::is_keyword_value(&w) && !call => {
            let m = p.start();
            p.bump();
            Some(m.complete(p, LITERAL))
        }
        _ if keywords::is_keyword_value(&w) => Some(name_expr(p)),
        _ if keywords::is_reserved(&w) => {
            p.error_expected("an expression");
            None
        }
        _ => Some(name_expr(p)),
    }
}

/// A name, a call, or a typed literal (`date '2024-01-01'`).
fn name_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let single_word = p.at(TokenKind::Word) && !p.nth_is_symbol(1, ".");
    let word = p.current_text().to_ascii_lowercase();
    let name = column_ref(p);
    if p.at_symbol("(") {
        return func_call(p, name, &word);
    }
    if single_word && p.at(TokenKind::String) {
        let m = name.precede(p);
        p.bump();
        return m.complete(p, TYPED_LITERAL);
    }
    name
}

/// `a`, `t.a`, `s.t.a`, `t.*`. A dot with no name after it is reported and kept.
fn column_ref(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    while p.at_symbol(".") {
        p.bump();
        if p.at_symbol("*") {
            p.bump();
            break;
        }
        if !path_part(p) {
            p.error_expected("a name after `.`");
            break;
        }
    }
    m.complete(p, COLUMN_REF)
}

/// A name after a `.`: quoted, or any word except a reserved one (so `u. FROM` recovers).
fn path_part(p: &mut Parser<'_>) -> bool {
    let ok = match p.current() {
        Some(TokenKind::QuotedIdent) => true,
        Some(TokenKind::Word) => !keywords::is_reserved(p.current_text()),
        _ => false,
    };
    if ok {
        p.bump();
    }
    ok
}

fn field_name(p: &mut Parser<'_>) {
    if !p.eat_symbol("*") && !path_part(p) {
        p.error_expected("a field name after `.`");
    }
}

/// A possibly dotted name used as a plain token run (collation, type). Reports `what` if missing.
pub(super) fn name_path(p: &mut Parser<'_>, what: &str) {
    if !matches!(p.current(), Some(TokenKind::QuotedIdent | TokenKind::Word)) {
        p.error_expected(what);
        return;
    }
    p.bump();
    while p.at_symbol(".") && matches!(p.nth(1), Some(TokenKind::QuotedIdent | TokenKind::Word)) {
        p.bump();
        p.bump();
    }
}

fn paren(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    if select::starts_query(p, 1) {
        p.bump();
        select::query(p, false);
        expect_close(p);
        return m.complete(p, SUBQUERY_EXPR);
    }
    p.bump();
    expr(p);
    let mut row = false;
    while p.eat_symbol(",") {
        row = true;
        expr(p);
    }
    expect_close(p);
    m.complete(p, if row { ROW_EXPR } else { PAREN_EXPR })
}

fn case_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    if !p.at_keyword("when") {
        expr(p);
    }
    while p.at_keyword("when") {
        let w = p.start();
        p.bump();
        expr(p);
        p.expect_keyword("then");
        expr(p);
        w.complete(p, WHEN_CLAUSE);
    }
    if p.at_keyword("else") {
        let e = p.start();
        p.bump();
        expr(p);
        e.complete(p, ELSE_CLAUSE);
    }
    p.expect_keyword("end");
    m.complete(p, CASE_EXPR)
}

fn cast_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    p.bump();
    expr(p);
    p.expect_keyword("as");
    if p.mysql() {
        mysql_cast_type(p);
    } else {
        type_name(p);
    }
    expect_close(p);
    m.complete(p, CAST_EXPR)
}

/// The type after `CAST(x AS` in MySQL: `SIGNED [INTEGER]`, `UNSIGNED`, `CHAR(10) CHARACTER SET x`,
/// `DECIMAL(10, 2)`, `JSON`, … Kept as written, up to the `)` or `,` that ends it.
fn mysql_cast_type(p: &mut Parser<'_>) {
    let m = p.start();
    if p.at_symbol(")") || p.at_statement_end() {
        p.error_expected("a type name");
    }
    skip_item(p);
    m.complete(p, TYPE_NAME);
}

/// `CONVERT(expr USING charset)` and `CONVERT(expr, type)`.
fn mysql_convert(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    p.bump();
    expr(p);
    if p.eat_keyword("using") {
        if !p.at(TokenKind::Word) && !p.at(TokenKind::QuotedIdent) {
            p.error_expected("a character set name");
        } else {
            p.bump();
        }
    } else if p.expect_symbol(",") {
        mysql_cast_type(p);
    }
    expect_close(p);
    m.complete(p, CAST_EXPR)
}

/// `INTERVAL expr unit`: the unit is a word (`DAY`, `HOUR_MINUTE`, …). The amount stops before
/// `+`/`-`, so `INTERVAL 1 DAY + x` adds `x` to the interval's date, not to its amount.
fn mysql_interval(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    expr_bp(p, ADD + 1);
    if p.at(TokenKind::Word) && !keywords::is_reserved(p.current_text()) {
        p.bump();
    } else {
        p.error_expected("an interval unit such as `DAY`");
    }
    m.complete(p, INTERVAL_EXPR)
}

/// `MATCH (a, b) AGAINST (expr [IN NATURAL LANGUAGE MODE | IN BOOLEAN MODE | WITH QUERY EXPANSION])`.
fn mysql_match(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    p.bump();
    expr_list(p);
    expect_close(p);
    p.expect_keyword("against");
    if p.expect_symbol("(") {
        expr_bp(p, PREDICATE + 1);
        while p.at(TokenKind::Word) {
            p.bump();
        }
        expect_close(p);
    }
    m.complete(p, MATCH_EXPR)
}

fn array_expr(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump(); // ARRAY
    if p.at_symbol("[") {
        array_elements(p);
        return m.complete(p, ARRAY_EXPR);
    }
    if p.at_symbol("(") {
        p.bump();
        select::query(p, false);
        expect_close(p);
        return m.complete(p, SUBQUERY_EXPR);
    }
    p.error_expected("`[` or `(` after `ARRAY`");
    m.complete(p, ARRAY_EXPR)
}

/// `[ elem, … ]`, where an element may itself be a bracketed list.
fn array_elements(p: &mut Parser<'_>) {
    p.bump(); // [
    if !p.at_symbol("]") {
        loop {
            if p.at_symbol("[") {
                let m = p.start();
                array_elements(p);
                m.complete(p, ARRAY_EXPR);
            } else {
                expr(p);
            }
            if !p.eat_symbol(",") {
                break;
            }
        }
    }
    p.expect_symbol("]");
}

/// Arguments of keyword-style functions (`EXTRACT(x FROM y)`, `TRIM(BOTH ' ' FROM s)`,
/// `POSITION(a IN b)`): expressions separated by commas or by these keywords.
const SPECIAL_SEPARATORS: [&str; 8] = [
    "from", "for", "in", "placing", "both", "leading", "trailing", "using",
];

fn special_function(name: &str) -> bool {
    matches!(
        name,
        "extract" | "substring" | "position" | "trim" | "overlay" | "normalize"
    )
}

fn func_call(p: &mut Parser<'_>, name: CompletedMarker, word: &str) -> CompletedMarker {
    let m = name.precede(p);
    let args = p.start();
    p.bump(); // (
    if special_function(word) {
        while !p.at_statement_end() && !p.at_symbol(")") {
            if SPECIAL_SEPARATORS.iter().any(|k| p.at_keyword(k)) || p.at_symbol(",") {
                p.bump();
            } else if expr_bp(p, OTHER_OP).is_none() {
                break;
            }
        }
    } else if !p.at_symbol(")") {
        if !p.eat_keyword("distinct") {
            p.eat_keyword("all");
        }
        p.eat_keyword("variadic");
        loop {
            call_arg(p);
            if !p.eat_symbol(",") {
                break;
            }
            p.eat_keyword("variadic");
        }
        if p.at_keyword("order") {
            select::order_by_clause(p);
        }
        mysql_call_tail(p);
    }
    expect_close(p);
    args.complete(p, ARG_LIST);
    if p.at_keyword("within") && p.nth_is_keyword(1, "group") {
        let w = p.start();
        p.bump();
        p.bump();
        if p.expect_symbol("(") {
            select::order_by_clause(p);
            expect_close(p);
        }
        w.complete(p, WITHIN_GROUP_CLAUSE);
    }
    if p.at_keyword("filter") && p.nth_is_symbol(1, "(") {
        let f = p.start();
        p.bump();
        p.bump();
        p.expect_keyword("where");
        expr(p);
        expect_close(p);
        f.complete(p, FILTER_CLAUSE);
    }
    let treats_nulls = match p.dialect() {
        Dialect::Postgres => p.at_keyword("ignore") || p.at_keyword("respect"),
        Dialect::MySql(_) => !p.mariadb() && p.at_keyword("respect"),
        Dialect::CockroachDb | Dialect::Sqlite => false,
    };
    if treats_nulls && p.nth_is_keyword(1, "nulls") {
        p.bump();
        p.bump();
    }
    if p.at_keyword("over") {
        select::over_clause(p);
    }
    m.complete(p, FUNC_CALL)
}

/// What MySQL puts at the end of an argument list: `GROUP_CONCAT(… SEPARATOR ',')` and
/// `JSON_TABLE(doc, path COLUMNS (…))`, the column definitions kept as written.
pub(super) fn mysql_call_tail(p: &mut Parser<'_>) {
    if !p.mysql() {
        return;
    }
    if p.eat_keyword("separator") {
        expr(p);
    } else if p.eat_keyword("columns") {
        if p.at_symbol("(") {
            let mut depth = 0usize;
            while !p.at_statement_end() {
                if p.at_symbol("(") {
                    depth += 1;
                } else if p.at_symbol(")") {
                    depth -= 1;
                }
                p.bump();
                if depth == 0 {
                    break;
                }
            }
        } else {
            p.error_expected("`(`");
        }
    }
}

fn call_arg(p: &mut Parser<'_>) {
    let m = p.start();
    let named = matches!(p.current(), Some(TokenKind::Word | TokenKind::QuotedIdent))
        && (p.nth_is_symbol(1, "=>") || p.nth_is_symbol(1, ":="));
    if named {
        p.bump();
        p.bump();
    }
    expr(p);
    m.complete(p, ARG);
}

/// A type name: `int`, `public.my_type`, `character varying(10)`, `timestamp(3) with time zone`,
/// `interval year to month`, `numeric(10, 2)[]`.
pub(super) fn type_name(p: &mut Parser<'_>) {
    let m = p.start();
    let first = match p.current() {
        Some(TokenKind::Word) if !keywords::is_reserved(p.current_text()) => {
            Some(p.current_text().to_ascii_lowercase())
        }
        Some(TokenKind::QuotedIdent) => Some(String::new()),
        _ => None,
    };
    let Some(first) = first else {
        p.error_expected("a type name");
        m.complete(p, TYPE_NAME);
        return;
    };
    p.bump();
    while p.at_symbol(".") && matches!(p.nth(1), Some(TokenKind::QuotedIdent | TokenKind::Word)) {
        p.bump();
        p.bump();
    }
    match first.as_str() {
        "double" => {
            p.eat_keyword("precision");
        }
        "national" => {
            if !p.eat_keyword("character") {
                p.eat_keyword("char");
            }
            p.eat_keyword("varying");
        }
        "character" | "char" | "bit" | "nchar" => {
            p.eat_keyword("varying");
        }
        "interval" => {
            const FIELDS: [&str; 7] = ["year", "month", "day", "hour", "minute", "second", "to"];
            while FIELDS.iter().any(|f| p.at_keyword(f)) {
                p.bump();
            }
        }
        _ => {}
    }
    if p.at_symbol("(") {
        p.bump();
        if !p.at_symbol(")") {
            expr_list(p);
        }
        expect_close(p);
    }
    if matches!(first.as_str(), "time" | "timestamp")
        && (p.at_keyword("with") || p.at_keyword("without"))
        && p.nth_is_keyword(1, "time")
    {
        p.bump();
        p.bump();
        p.expect_keyword("zone");
    }
    if p.at_keyword("array") && !p.nth_is_symbol(1, "(") {
        p.bump();
    }
    while p.at_symbol("[") {
        p.bump();
        if !p.at_symbol("]") {
            expr(p);
        }
        p.expect_symbol("]");
    }
    m.complete(p, TYPE_NAME);
}
