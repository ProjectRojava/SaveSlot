//! Queries: `WITH`, set operations, `SELECT` blocks, `FROM` and joins, windows, `VALUES`,
//! `TABLE`, `ORDER BY`, `LIMIT` and locking.

use crate::Dialect;
use crate::keywords;
use crate::lexer::TokenKind;
use crate::parser::{CompletedMarker, MAX_CHAIN, Parser};
use crate::syntax_kind::SyntaxKind::*;

use super::expr::{
    COMPARE, OTHER_OP, expect_close, expr, expr_bp, expr_list, mysql_call_tail, name_path,
    type_name,
};

/// Does a query start at the `n`-th token ahead (after any run of opening parentheses)?
pub(super) fn starts_query(p: &Parser<'_>, n: usize) -> bool {
    let mut i = n;
    while p.nth_is_symbol(i, "(") {
        i += 1;
    }
    ["select", "with", "values", "table"]
        .iter()
        .any(|k| p.nth_is_keyword(i, k))
}

pub(super) fn at_dml(p: &Parser<'_>) -> bool {
    super::dml::starts_dml(p)
}

/// A complete query as a `SELECT_STMT`. With `top`, it is a whole statement: leftover tokens are
/// kept in an `ERROR` node inside it, and a `WITH` in front of `INSERT`/`UPDATE`/`DELETE` makes the
/// statement an `OPAQUE_STMT` until DML has a grammar.
pub(super) fn query(p: &mut Parser<'_>, top: bool) -> CompletedMarker {
    let m = p.start();
    if !p.enter() {
        super::recover_to_statement_end(p);
        return m.complete(p, SELECT_STMT);
    }
    if p.at_keyword("with") {
        with_clause(p);
        if top && at_dml(p) {
            let kind = super::dml::body(p);
            super::finish_statement(p);
            p.leave();
            return m.complete(p, kind);
        }
    }
    set_expr(p, 0);
    trailing_clauses(p);
    if top {
        super::finish_statement(p);
    }
    p.leave();
    m.complete(p, SELECT_STMT)
}

/// `ORDER BY`, `LIMIT`, `OFFSET`, `FETCH` and locking clauses, in any order.
pub(super) fn trailing_clauses(p: &mut Parser<'_>) {
    loop {
        if p.at_keyword("order") {
            order_by_clause(p);
        } else if p.at_keyword("limit") {
            let l = p.start();
            p.bump();
            if !p.eat_keyword("all") {
                expr(p);
                // MySQL's `LIMIT offset, count`.
                if p.mysql() && p.eat_symbol(",") {
                    expr(p);
                }
            }
            l.complete(p, LIMIT_CLAUSE);
        } else if p.at_keyword("offset") {
            let l = p.start();
            p.bump();
            expr(p);
            if !p.eat_keyword("row") {
                p.eat_keyword("rows");
            }
            l.complete(p, OFFSET_CLAUSE);
        } else if p.at_keyword("fetch") {
            fetch_clause(p);
        } else if p.at_keyword("for") {
            locking_clause(p);
        } else if p.mysql() && p.at_keyword("lock") && p.nth_is_keyword(1, "in") {
            let m = p.start();
            p.bump();
            p.bump();
            p.expect_keyword("share");
            p.expect_keyword("mode");
            m.complete(p, LOCKING_CLAUSE);
        } else if p.mysql() && p.at_keyword("into") {
            mysql_into(p);
        } else {
            break;
        }
    }
}

fn with_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // WITH
    p.eat_keyword("recursive");
    loop {
        cte(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
    m.complete(p, WITH_CLAUSE);
}

fn cte(p: &mut Parser<'_>) {
    let m = p.start();
    if !name_token(p) {
        p.error_expected("a CTE name");
    }
    if p.at_symbol("(") {
        column_list(p, false);
    }
    p.expect_keyword("as");
    if p.eat_keyword("not") {
        p.expect_keyword("materialized");
    } else {
        p.eat_keyword("materialized");
    }
    if p.expect_symbol("(") {
        if starts_query(p, 0) {
            query(p, false);
            expect_close(p);
        } else if at_dml(p) {
            let o = p.start();
            let kind = super::dml::body(p);
            o.complete(p, kind);
            expect_close(p);
        } else {
            p.error_expected("a query");
            expect_close(p);
        }
    }
    m.complete(p, CTE);
}

/// `( name [type], … )`. Types are allowed in `AS alias (a int, b text)` of function tables.
pub(super) fn column_list(p: &mut Parser<'_>, with_types: bool) {
    let m = p.start();
    p.bump(); // (
    loop {
        if !name_token(p) {
            p.error_expected("a column name");
            break;
        }
        if with_types && !p.at_symbol(",") && !p.at_symbol(")") {
            type_name(p);
        }
        if !p.eat_symbol(",") {
            break;
        }
    }
    expect_close(p);
    m.complete(p, COLUMN_LIST);
}

/// A name usable as a column, table or alias: a quoted identifier or a non-reserved word.
pub(super) fn name_token(p: &mut Parser<'_>) -> bool {
    let ok = match p.current() {
        Some(TokenKind::QuotedIdent) => true,
        Some(TokenKind::Word) => keywords::is_name(p.current_text()),
        _ => false,
    };
    if ok {
        p.bump();
    }
    ok
}

/// `UNION | EXCEPT` bind looser than `INTERSECT`.
fn set_expr(p: &mut Parser<'_>, min_bp: u8) -> Option<CompletedMarker> {
    let mut lhs = set_operand(p)?;
    let mut chain = 0;
    loop {
        chain += 1;
        if chain > MAX_CHAIN {
            p.error("query is too long");
            super::recover_to_statement_end(p);
            break;
        }
        let bp = if p.at_keyword("union") || p.at_keyword("except") {
            1
        } else if p.at_keyword("intersect") {
            2
        } else {
            break;
        };
        if bp < min_bp {
            break;
        }
        let m = lhs.precede(p);
        p.bump();
        if !p.eat_keyword("all") {
            p.eat_keyword("distinct");
        }
        set_expr(p, bp + 1);
        lhs = m.complete(p, SET_OP);
    }
    Some(lhs)
}

fn set_operand(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    if p.at_keyword("select") {
        Some(select_core(p))
    } else if p.at_keyword("values") {
        Some(values_clause(p))
    } else if p.at_keyword("table") {
        let m = p.start();
        p.bump();
        p.eat_keyword("only");
        name_path(p, "a table name");
        Some(m.complete(p, TABLE_CLAUSE))
    } else if p.at_symbol("(") {
        let m = p.start();
        p.bump();
        query(p, false);
        expect_close(p);
        Some(m.complete(p, PAREN_QUERY))
    } else {
        p.error_expected("`SELECT`, `VALUES`, `TABLE` or `(`");
        None
    }
}

pub(super) fn values_clause(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump();
    loop {
        let r = p.start();
        if p.expect_symbol("(") {
            // `INSERT … VALUES ()` is MySQL's way to insert a row of defaults.
            if !(p.mysql() && p.at_symbol(")")) {
                expr_list(p);
            }
            expect_close(p);
        }
        r.complete(p, VALUES_ROW);
        if !p.eat_symbol(",") {
            break;
        }
    }
    m.complete(p, VALUES_CLAUSE)
}

/// Words that may follow `SELECT` in MySQL and MariaDB.
const MYSQL_SELECT_MODIFIERS: [&str; 11] = [
    "all",
    "distinct",
    "distinctrow",
    "high_priority",
    "straight_join",
    "sql_small_result",
    "sql_big_result",
    "sql_buffer_result",
    "sql_cache",
    "sql_no_cache",
    "sql_calc_found_rows",
];

/// `INTO @a, @b`, `INTO x`, `INTO OUTFILE 'f' …`, `INTO DUMPFILE 'f'`. The file options are kept
/// as written.
fn mysql_into(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump();
    if p.at_keyword("outfile") || p.at_keyword("dumpfile") {
        p.bump();
        expr(p);
        while !p.at_statement_end()
            && !p.at_symbol(")")
            && !p.at_keyword("for")
            && !p.at_keyword("lock")
        {
            p.bump();
        }
    } else {
        loop {
            if p.at(TokenKind::UserVariable) {
                p.bump();
            } else if !name_token(p) {
                p.error_expected("a variable name");
                break;
            }
            if !p.eat_symbol(",") {
                break;
            }
        }
    }
    m.complete(p, INTO_CLAUSE);
}

/// MySQL's `USE|IGNORE|FORCE INDEX|KEY [FOR JOIN|ORDER BY|GROUP BY] (name, …)` after a table.
fn mysql_index_hints(p: &mut Parser<'_>) {
    while p.mysql()
        && (p.at_keyword("use") || p.at_keyword("ignore") || p.at_keyword("force"))
        && (p.nth_is_keyword(1, "index") || p.nth_is_keyword(1, "key"))
    {
        let m = p.start();
        p.bump();
        p.bump();
        if p.eat_keyword("for") && !p.eat_keyword("join") {
            if p.at_keyword("order") || p.at_keyword("group") {
                p.bump();
                p.expect_keyword("by");
            } else {
                p.error_expected("`JOIN`, `ORDER BY` or `GROUP BY`");
            }
        }
        if p.expect_symbol("(") {
            while matches!(p.current(), Some(TokenKind::Word | TokenKind::QuotedIdent)) {
                p.bump();
                if !p.eat_symbol(",") {
                    break;
                }
            }
            expect_close(p);
        }
        m.complete(p, INDEX_HINT);
    }
}

/// MariaDB's `FOR SYSTEM_TIME AS OF x | ALL | BETWEEN a AND b | FROM a TO b` after a table.
fn mariadb_system_time(p: &mut Parser<'_>) {
    if !(p.mariadb() && p.at_keyword("for") && p.nth_is_keyword(1, "system_time")) {
        return;
    }
    let m = p.start();
    p.bump();
    p.bump();
    if p.eat_keyword("as") {
        p.expect_keyword("of");
        expr_bp(p, COMPARE);
    } else if p.eat_keyword("all") {
    } else if p.eat_keyword("between") {
        expr_bp(p, COMPARE);
        p.expect_keyword("and");
        expr_bp(p, COMPARE);
    } else if p.eat_keyword("from") {
        expr_bp(p, COMPARE);
        p.expect_keyword("to");
        expr_bp(p, COMPARE);
    } else {
        p.error_expected("`AS OF`, `ALL`, `BETWEEN` or `FROM`");
    }
    m.complete(p, TEMPORAL_CLAUSE);
}

fn select_core(p: &mut Parser<'_>) -> CompletedMarker {
    let m = p.start();
    p.bump(); // SELECT
    if p.mysql() {
        while MYSQL_SELECT_MODIFIERS.iter().any(|k| p.at_keyword(k)) {
            p.bump();
        }
    } else if p.eat_keyword("distinct") {
        if p.at_keyword("on") {
            p.bump();
            if p.expect_symbol("(") {
                expr_list(p);
                expect_close(p);
            }
        }
    } else {
        p.eat_keyword("all");
    }
    select_clause(p);
    if p.mysql() && p.at_keyword("into") {
        mysql_into(p);
    } else if p.at_keyword("into") {
        let i = p.start();
        p.bump();
        for kw in ["temporary", "temp", "unlogged"] {
            p.eat_keyword(kw);
        }
        p.eat_keyword("table");
        name_path(p, "a table name");
        i.complete(p, INTO_CLAUSE);
    }
    if p.at_keyword("from") {
        from_clause(p);
    }
    if p.at_keyword("where") {
        let w = p.start();
        p.bump();
        expr(p);
        w.complete(p, WHERE_CLAUSE);
    }
    if p.at_keyword("group") {
        group_by_clause(p);
    }
    if p.at_keyword("having") {
        let h = p.start();
        p.bump();
        expr(p);
        h.complete(p, HAVING_CLAUSE);
    }
    if p.at_keyword("window") {
        window_clause(p);
    }
    m.complete(p, SELECT_CORE)
}

fn select_clause(p: &mut Parser<'_>) {
    let m = p.start();
    // `SELECT FROM t` and a bare `SELECT` are valid: the list may be empty.
    if !at_select_list_end(p) {
        select_items(p);
    }
    m.complete(p, SELECT_CLAUSE);
}

fn at_select_list_end(p: &Parser<'_>) -> bool {
    p.at_statement_end()
        || p.at_symbol(")")
        || [
            "from",
            "into",
            "where",
            "group",
            "having",
            "window",
            "order",
            "limit",
            "offset",
            "fetch",
            "for",
            "union",
            "intersect",
            "except",
        ]
        .iter()
        .any(|k| p.at_keyword(k))
}

/// Comma-separated select items, as after `SELECT` and `RETURNING`.
pub(super) fn select_items(p: &mut Parser<'_>) {
    loop {
        select_item(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
}

fn select_item(p: &mut Parser<'_>) {
    let m = p.start();
    expr(p);
    alias(p, false);
    m.complete(p, SELECT_ITEM);
}

/// `[AS] name`. After `AS` any word is a valid label in a select list; without it only names.
pub(super) fn alias(p: &mut Parser<'_>, table: bool) -> bool {
    if p.at_keyword("as") && !as_of_system_time(p) {
        let m = p.start();
        p.bump();
        let ok = if table {
            name_token(p)
        } else {
            let label = matches!(p.current(), Some(TokenKind::QuotedIdent | TokenKind::Word));
            if label {
                p.bump();
            }
            label
        };
        if !ok {
            p.error_expected("an alias after `AS`");
        }
        m.complete(p, ALIAS);
        return true;
    }
    // Words that start the next clause, not an alias, in MySQL (`t USE INDEX (i)`, `UPDATE t SET`).
    let clause_word = p.mysql()
        && (["use", "ignore", "force", "set", "lock", "straight_join"]
            .iter()
            .any(|k| p.at_keyword(k))
            || (p.at_keyword("partition") && p.nth_is_symbol(1, "(")));
    if matches!(p.current(), Some(TokenKind::QuotedIdent))
        || (p.at(TokenKind::Word)
            && keywords::is_name(p.current_text())
            && !as_of_system_time(p)
            && !clause_word)
    {
        let m = p.start();
        p.bump();
        m.complete(p, ALIAS);
        return true;
    }
    false
}

/// CockroachDB's `AS OF SYSTEM TIME`, which is not an alias.
fn as_of_system_time(p: &Parser<'_>) -> bool {
    p.dialect() == Dialect::CockroachDb
        && p.at_keyword("as")
        && p.nth_is_keyword(1, "of")
        && p.nth_is_keyword(2, "system")
}

pub(super) fn from_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // FROM
    loop {
        table_ref(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
    if as_of_system_time(p) {
        let a = p.start();
        p.bump();
        p.bump();
        p.bump();
        p.expect_keyword("time");
        expr(p);
        a.complete(p, AS_OF_CLAUSE);
    }
    m.complete(p, FROM_CLAUSE);
}

pub(super) fn table_ref(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    if !p.enter() {
        super::recover_to_statement_end(p);
        return None;
    }
    let r = table_ref_inner(p);
    p.leave();
    r
}

fn table_ref_inner(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let mut lhs = table_primary(p)?;
    let mut chain = 0;
    loop {
        chain += 1;
        if chain > MAX_CHAIN {
            p.error("join list is too long");
            super::recover_to_statement_end(p);
            break;
        }
        let natural = p.at_keyword("natural");
        let kw = if natural { 1 } else { 0 };
        let is_join_word = |i: usize| {
            ["inner", "left", "right", "full", "cross", "join"]
                .iter()
                .any(|k| p.nth_is_keyword(i, k))
                || (p.mysql() && p.nth_is_keyword(i, "straight_join"))
        };
        if !is_join_word(kw) {
            break;
        }
        let m = lhs.precede(p);
        if natural {
            p.bump();
        }
        let kind = p.current_text().to_ascii_lowercase();
        if kind == "straight_join" {
            p.bump();
        } else {
            if kind != "join" {
                p.bump();
                if kind != "inner" && kind != "cross" {
                    p.eat_keyword("outer");
                }
            }
            p.expect_keyword("join");
        }
        if table_primary(p).is_none() {
            // The error is reported; let the join stand without its right side.
        }
        if p.at_keyword("on") {
            let c = p.start();
            p.bump();
            expr(p);
            c.complete(p, JOIN_ON);
        } else if p.at_keyword("using") {
            let c = p.start();
            p.bump();
            if p.at_symbol("(") {
                column_list(p, false);
            } else {
                p.error_expected("`(`");
            }
            if p.at_keyword("as") {
                alias(p, true);
            }
            c.complete(p, JOIN_USING);
        } else if !natural
            && kind != "cross"
            // MySQL reads `a JOIN b` without a condition as a cross join.
            && !(p.mysql() && matches!(kind.as_str(), "join" | "inner" | "straight_join"))
        {
            p.error_expected("`ON` or `USING`");
        }
        lhs = m.complete(p, JOIN_CLAUSE);
    }
    Some(lhs)
}

fn table_primary(p: &mut Parser<'_>) -> Option<CompletedMarker> {
    let lateral = p.at_keyword("lateral");
    if lateral
        && !p.nth_is_symbol(1, "(")
        && !matches!(p.nth(1), Some(TokenKind::Word | TokenKind::QuotedIdent))
    {
        p.error_expected("a subquery or function after `LATERAL`");
        return None;
    }
    let m = p.start();
    if lateral {
        p.bump();
    }
    if p.at_symbol("(") {
        if starts_query(p, 1) {
            p.bump();
            query(p, false);
            expect_close(p);
            table_alias(p);
            return Some(m.complete(p, SUBQUERY_REF));
        }
        p.bump();
        table_ref(p);
        expect_close(p);
        table_alias(p);
        return Some(m.complete(p, PAREN_TABLE_REF));
    }
    if p.at_keyword("rows") && p.nth_is_keyword(1, "from") {
        p.bump();
        p.bump();
        if p.expect_symbol("(") {
            expr_list(p);
            expect_close(p);
        }
        p.bump_if_ordinality();
        table_alias_with_types(p);
        return Some(m.complete(p, FUNC_TABLE_REF));
    }
    p.eat_keyword("only");
    if !matches!(p.current(), Some(TokenKind::QuotedIdent))
        && !(p.at(TokenKind::Word)
            && (keywords::is_name(p.current_text())
                || keywords::is_type_func_name(p.current_text()) && p.nth_is_symbol(1, "(")))
    {
        p.error_expected("a table name");
        m.abandon(p);
        return None;
    }
    // A function call used as a table, or a table name.
    p.bump();
    while p.at_symbol(".") {
        p.bump();
        if !matches!(p.current(), Some(TokenKind::QuotedIdent | TokenKind::Word)) {
            p.error_expected("a name after `.`");
            break;
        }
        p.bump();
    }
    if p.at_symbol("(") {
        p.bump();
        if !p.at_symbol(")") {
            expr_list(p);
            mysql_call_tail(p);
        }
        expect_close(p);
        p.bump_if_ordinality();
        table_alias_with_types(p);
        return Some(m.complete(p, FUNC_TABLE_REF));
    }
    p.eat_symbol("*");
    if p.dialect() == Dialect::CockroachDb && p.at_symbol("@") {
        index_hint(p);
    }
    if p.mysql() && p.at_keyword("partition") && p.nth_is_symbol(1, "(") {
        p.bump();
        column_list(p, false);
    }
    mariadb_system_time(p);
    if p.at_keyword("tablesample") {
        let t = p.start();
        p.bump();
        name_path(p, "a sampling method");
        if p.expect_symbol("(") {
            expr_list(p);
            expect_close(p);
        }
        if p.at_keyword("repeatable") {
            p.bump();
            if p.expect_symbol("(") {
                expr(p);
                expect_close(p);
            }
        }
        t.complete(p, TABLESAMPLE_CLAUSE);
    }
    table_alias(p);
    mysql_index_hints(p);
    Some(m.complete(p, TABLE_REF))
}

/// CockroachDB `t@idx`, `t@{FORCE_INDEX=idx}`.
fn index_hint(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // @
    if p.at_symbol("{") {
        while !p.at_statement_end() && !p.at_symbol("}") {
            p.bump();
        }
        p.expect_symbol("}");
    } else if matches!(p.current(), Some(TokenKind::QuotedIdent | TokenKind::Word)) {
        // Any word: `@primary` names the primary index, though `primary` is reserved.
        p.bump();
    } else {
        p.error_expected("an index name after `@`");
    }
    m.complete(p, INDEX_HINT);
}

fn table_alias(p: &mut Parser<'_>) {
    if alias(p, true) && p.at_symbol("(") {
        column_list(p, false);
    }
}

fn table_alias_with_types(p: &mut Parser<'_>) {
    if alias(p, true) && p.at_symbol("(") {
        column_list(p, true);
    }
}

impl Parser<'_> {
    /// `WITH ORDINALITY` after a function table.
    fn bump_if_ordinality(&mut self) {
        if self.at_keyword("with") && self.nth_is_keyword(1, "ordinality") {
            self.bump();
            self.bump();
        }
    }
}

fn group_by_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // GROUP
    p.expect_keyword("by");
    if !p.eat_keyword("all") {
        p.eat_keyword("distinct");
    }
    loop {
        grouping_element(p);
        if !p.eat_symbol(",") {
            break;
        }
    }
    m.complete(p, GROUP_BY_CLAUSE);
}

fn grouping_element(p: &mut Parser<'_>) {
    if p.at_keyword("grouping") && p.nth_is_keyword(1, "sets") {
        let m = p.start();
        p.bump();
        p.bump();
        if p.expect_symbol("(") {
            loop {
                grouping_element(p);
                if !p.eat_symbol(",") {
                    break;
                }
            }
            expect_close(p);
        }
        m.complete(p, GROUPING_SETS);
    } else if p.at_symbol("(") && p.nth_is_symbol(1, ")") {
        let m = p.start();
        p.bump();
        p.bump();
        m.complete(p, PAREN_EXPR);
    } else {
        expr(p);
    }
}

fn window_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // WINDOW
    loop {
        let d = p.start();
        if !name_token(p) {
            p.error_expected("a window name");
        }
        p.expect_keyword("as");
        window_spec(p);
        d.complete(p, WINDOW_DEF);
        if !p.eat_symbol(",") {
            break;
        }
    }
    m.complete(p, WINDOW_CLAUSE);
}

pub(super) fn over_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // OVER
    if p.at_symbol("(") {
        window_spec(p);
    } else if !name_token(p) {
        p.error_expected("a window name or `(`");
    }
    m.complete(p, OVER_CLAUSE);
}

fn window_spec(p: &mut Parser<'_>) {
    let m = p.start();
    if p.expect_symbol("(") {
        let starts_clause = |p: &Parser<'_>| {
            ["partition", "order", "range", "rows", "groups"]
                .iter()
                .any(|k| p.at_keyword(k))
        };
        if !starts_clause(p) && !p.at_symbol(")") {
            name_token(p);
        }
        if p.at_keyword("partition") {
            let c = p.start();
            p.bump();
            p.expect_keyword("by");
            expr_list(p);
            c.complete(p, PARTITION_BY_CLAUSE);
        }
        if p.at_keyword("order") {
            order_by_clause(p);
        }
        if p.at_keyword("range") || p.at_keyword("rows") || p.at_keyword("groups") {
            frame_clause(p);
        }
        expect_close(p);
    }
    m.complete(p, WINDOW_SPEC);
}

fn frame_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump();
    if p.eat_keyword("between") {
        frame_bound(p);
        p.expect_keyword("and");
        frame_bound(p);
    } else {
        frame_bound(p);
    }
    if p.eat_keyword("exclude") {
        if p.eat_keyword("current") {
            p.expect_keyword("row");
        } else if p.eat_keyword("no") {
            p.expect_keyword("others");
        } else if !p.eat_keyword("group") && !p.eat_keyword("ties") {
            p.error_expected("`CURRENT ROW`, `GROUP`, `TIES` or `NO OTHERS`");
        }
    }
    m.complete(p, FRAME_CLAUSE);
}

fn frame_bound(p: &mut Parser<'_>) {
    let m = p.start();
    if p.eat_keyword("unbounded") {
        if !p.eat_keyword("preceding") {
            p.expect_keyword("following");
        }
    } else if p.eat_keyword("current") {
        p.expect_keyword("row");
    } else {
        expr_bp(p, OTHER_OP);
        if !p.eat_keyword("preceding") {
            p.expect_keyword("following");
        }
    }
    m.complete(p, FRAME_BOUND);
}

pub(super) fn order_by_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // ORDER
    p.expect_keyword("by");
    loop {
        let s = p.start();
        expr(p);
        if p.at_keyword("using") {
            p.bump();
            if matches!(p.current(), Some(TokenKind::Operator)) {
                p.bump();
            } else {
                p.error_expected("an operator after `USING`");
            }
        } else if !p.eat_keyword("asc") {
            p.eat_keyword("desc");
        }
        if p.eat_keyword("nulls") && !p.eat_keyword("first") {
            p.expect_keyword("last");
        }
        s.complete(p, SORT_ITEM);
        if !p.eat_symbol(",") {
            break;
        }
    }
    m.complete(p, ORDER_BY_CLAUSE);
}

fn fetch_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // FETCH
    if !p.eat_keyword("first") {
        p.expect_keyword("next");
    }
    if !p.at_keyword("row") && !p.at_keyword("rows") {
        expr_bp(p, OTHER_OP);
    }
    if !p.eat_keyword("row") {
        p.expect_keyword("rows");
    }
    if p.eat_keyword("with") {
        p.expect_keyword("ties");
    } else {
        p.expect_keyword("only");
    }
    m.complete(p, FETCH_CLAUSE);
}

pub(super) fn locking_clause(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump(); // FOR
    if p.eat_keyword("no") {
        p.expect_keyword("key");
        p.expect_keyword("update");
    } else if p.mysql() && p.at_keyword("share") {
        p.bump();
    } else if !p.eat_keyword("update") {
        p.eat_keyword("key");
        p.expect_keyword("share");
    }
    if p.eat_keyword("of") {
        loop {
            name_path(p, "a table name");
            if !p.eat_symbol(",") {
                break;
            }
        }
    }
    if p.mariadb() && p.eat_keyword("wait") {
        expr(p);
    } else if !p.eat_keyword("nowait") && p.eat_keyword("skip") {
        p.expect_keyword("locked");
    }
    m.complete(p, LOCKING_CLAUSE);
}
