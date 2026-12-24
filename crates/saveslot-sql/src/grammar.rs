//! The grammar. Queries (11c) have a real grammar; every other statement is an `OPAQUE_STMT` until
//! its grammar lands (11d). The framing decides where a statement ends in either case: at the next
//! `;`, except inside a SQL-standard function body, and at a psql meta-command.

mod ddl;
mod dml;
mod expr;
mod mysql_ddl;
mod select;
mod session;

use crate::Dialect;
use crate::keywords;
use crate::lexer::TokenKind;
use crate::parser::Parser;
use crate::syntax_kind::SyntaxKind;

pub(crate) fn root(p: &mut Parser<'_>) {
    let m = p.start();
    while !p.eof() {
        match p.current() {
            Some(TokenKind::Semicolon) => p.bump(),
            Some(TokenKind::MetaCommand) => meta_statement(p),
            _ => statement(p),
        }
    }
    m.complete(p, SyntaxKind::ROOT);
}

/// A psql meta-command, or MySQL's `DELIMITER x`, which only the lexer produces for MySQL.
fn meta_statement(p: &mut Parser<'_>) {
    let kind = if matches!(p.dialect(), Dialect::MySql(_)) {
        SyntaxKind::DELIMITER_STMT
    } else {
        SyntaxKind::META_STMT
    };
    let m = p.start();
    p.bump();
    m.complete(p, kind);
}

fn statement(p: &mut Parser<'_>) {
    let compound = mysql_compound(p);
    p.set_compound(compound);
    if select::starts_query(p, 0) {
        select::query(p, true);
        p.set_compound(false);
        return;
    }
    let m = p.start();
    let kind = statement_body(p);
    finish_statement(p);
    m.complete(p, kind);
    p.set_compound(false);
}

/// Is the statement at the cursor a MySQL one whose body may contain `;`: a routine, trigger or
/// event, or MariaDB's `BEGIN NOT ATOMIC`? Found from its first tokens (a `DEFINER = x` and the
/// like come between `CREATE` and the object kind).
fn mysql_compound(p: &Parser<'_>) -> bool {
    if !matches!(p.dialect(), Dialect::MySql(_)) {
        return false;
    }
    if p.at_keyword("begin") {
        return p.nth_is_keyword(1, "not") && p.nth_is_keyword(2, "atomic");
    }
    if !p.at_keyword("create") {
        return false;
    }
    for n in 1..16 {
        match p.nth(n) {
            None | Some(TokenKind::Semicolon | TokenKind::MetaCommand) => break,
            Some(TokenKind::Word) => {}
            Some(_) => continue,
        }
        match p.nth_text(n).to_ascii_lowercase().as_str() {
            "procedure" | "function" | "trigger" | "event" => return true,
            // `DEFINER = user` names an account, not the kind of object.
            "user" if p.nth_is_symbol(n - 1, "=") => {}
            "table" | "view" | "index" | "database" | "schema" | "user" | "role" | "server"
            | "sequence" | "temporary" | "unique" | "fulltext" | "spatial" | "tablespace"
            | "logfile" | "resource" => return false,
            _ => {}
        }
    }
    false
}

/// Parse a statement that is not a plain query, by its first word, and say which node it is.
/// Statements without a grammar (and the other dialects' statements) are `OPAQUE_STMT`.
fn statement_body(p: &mut Parser<'_>) -> SyntaxKind {
    use SyntaxKind::*;
    if dml::starts_dml(p) {
        return dml::body(p);
    }
    let word = if p.at(TokenKind::Word) {
        p.current_text().to_ascii_lowercase()
    } else {
        String::new()
    };
    let dialect = p.dialect();
    match word.as_str() {
        "create" => ddl::create_body(p),
        "alter" => ddl::alter_body(p),
        "drop" => ddl::drop_body(p),
        "truncate" => ddl::truncate_body(p),
        "comment" if p.nth_is_keyword(1, "on") => ddl::comment_body(p),
        "grant" | "revoke" => ddl::grant_body(p),
        "begin" if p.compound() => {
            skip_tail(p, false);
            OPAQUE_STMT
        }
        "begin" | "start" | "commit" | "end" | "rollback" | "abort" | "savepoint" | "release" => {
            session::loose(p, TX_STMT)
        }
        "set" | "reset" => session::loose(p, SET_STMT),
        "show" if p.mysql() && ends_after(p, 1) => {
            p.bump();
            p.error_expected("what to `SHOW`");
            SHOW_STMT
        }
        "show" => session::loose(p, SHOW_STMT),
        // SQLite and MySQL have `REPLACE`; PostgreSQL and CockroachDB do not.
        "replace" if matches!(dialect, Dialect::Postgres | Dialect::CockroachDb) => {
            p.error("`REPLACE` is not a statement here; use `INSERT … ON CONFLICT DO UPDATE`");
            skip_tail(p, false);
            OPAQUE_STMT
        }
        "use" if p.mysql() => {
            p.bump();
            target_ref(p);
            OPAQUE_STMT
        }
        "pragma" if dialect == Dialect::Sqlite => session::loose(p, PRAGMA_STMT),
        "attach" | "detach" if dialect == Dialect::Sqlite => session::loose(p, ATTACH_STMT),
        "backup" if dialect == Dialect::CockroachDb => session::loose(p, BACKUP_STMT),
        "restore" if dialect == Dialect::CockroachDb => session::loose(p, RESTORE_STMT),
        _ => {
            skip_tail(p, false);
            OPAQUE_STMT
        }
    }
}

/// Does the statement end right after the `n`-th token ahead (`n = 1`: after the current word)?
fn ends_after(p: &Parser<'_>, n: usize) -> bool {
    matches!(
        p.nth(n),
        None | Some(TokenKind::Semicolon | TokenKind::MetaCommand)
    )
}

pub(super) fn at_any(p: &Parser<'_>, keywords: &[&str]) -> bool {
    keywords.iter().any(|k| p.at_keyword(k))
}

/// The relation or object a statement acts on: `[schema.]name`, `t *`, and CockroachDB's
/// `t@index`. Reports and returns `false` if there is no name.
pub(super) fn target_ref(p: &mut Parser<'_>) -> bool {
    let is_name = |p: &Parser<'_>| match p.current() {
        Some(TokenKind::QuotedIdent) => true,
        Some(TokenKind::Word) => !keywords::is_reserved(p.current_text()),
        _ => false,
    };
    if !is_name(p) {
        p.error_expected("a name");
        return false;
    }
    let m = p.start();
    p.bump();
    while p.at_symbol(".") {
        p.bump();
        // MySQL privilege levels: `db.*`.
        if p.mysql() && p.at_symbol("*") {
            break;
        }
        if !is_name(p) {
            p.error_expected("a name after `.`");
            break;
        }
        p.bump();
    }
    p.eat_symbol("*");
    if p.dialect() == Dialect::CockroachDb
        && p.at_symbol("@")
        && matches!(p.nth(1), Some(TokenKind::Word | TokenKind::QuotedIdent))
    {
        p.bump();
        p.bump();
    }
    m.complete(p, SyntaxKind::TARGET_REF);
    true
}

/// Consume tokens up to a `,` or `)` at this nesting level, or the end of the statement.
pub(super) fn skip_item(p: &mut Parser<'_>) {
    let mut nested = 0usize;
    while !p.at_statement_end() {
        if p.at_symbol(")") {
            if nested == 0 {
                break;
            }
            nested -= 1;
        } else if p.at_symbol("(") {
            nested += 1;
        } else if nested == 0 && p.at_symbol(",") {
            break;
        }
        p.bump();
    }
}

/// Consume the rest of a statement without a grammar, reporting only what is wrong with its shape
/// (unmatched or missing parentheses; unterminated literals are reported by the parser). With
/// `sqlite_trigger`, the `BEGIN … END` body of a SQLite trigger may contain `;`.
pub(super) fn skip_tail(p: &mut Parser<'_>, sqlite_trigger: bool) {
    if p.compound() {
        return compound_tail(p);
    }
    let mut parens = 0usize;
    let mut atomic_depth = 0usize;
    let mut prev_begin = false;
    while let Some(kind) = p.current() {
        if kind == TokenKind::MetaCommand || (kind == TokenKind::Semicolon && atomic_depth == 0) {
            break;
        }
        let is_begin = kind == TokenKind::Word && p.at_keyword("begin");
        if kind == TokenKind::Word {
            if atomic_depth > 0 {
                if p.at_keyword("case") {
                    atomic_depth += 1;
                } else if p.at_keyword("end") {
                    atomic_depth -= 1;
                }
            } else if (prev_begin && p.at_keyword("atomic")) || (sqlite_trigger && is_begin) {
                atomic_depth = 1;
            }
        }
        prev_begin = is_begin;
        match (kind, p.current_text()) {
            (TokenKind::Punct, "(") => parens += 1,
            (TokenKind::Punct, ")") if parens == 0 => {
                p.error_and_bump("unmatched `)`");
                continue;
            }
            (TokenKind::Punct, ")") => parens -= 1,
            _ => {}
        }
        p.bump();
    }
    if parens > 0 {
        p.error("expected `)` before the end of the statement");
    }
}

/// The tail of a MySQL routine, trigger or event: `;` ends the statement only outside its blocks.
/// Blocks are `BEGIN … END`, `CASE … END [CASE]` and, where a statement can start, `IF … END IF`,
/// `WHILE … END WHILE`, `LOOP … END LOOP` and `REPEAT … END REPEAT`. A client `DELIMITER` ends the
/// statement wherever it is, so only a real `;` is looked at here.
fn compound_tail(p: &mut Parser<'_>) {
    // Where a statement can start inside a body: after these, `IF` is a statement, not `IF(a, b, c)`.
    const STARTS: [&str; 10] = [
        ";", "begin", "then", "else", "do", "loop", "repeat", ":", ")", "row",
    ];
    let mut depth = 0usize;
    let mut parens = 0usize;
    let mut prev = String::new();
    while let Some(kind) = p.current() {
        let text = p.current_text().to_ascii_lowercase();
        let delimiter = kind == TokenKind::Semicolon && text != ";";
        if kind == TokenKind::MetaCommand
            || delimiter
            || (kind == TokenKind::Semicolon && depth == 0)
        {
            break;
        }
        if kind == TokenKind::Word {
            let at_start = prev.is_empty() || STARTS.contains(&prev.as_str());
            match text.as_str() {
                "begin" => depth += 1,
                "case" if prev != "end" => depth += 1,
                "if" | "while" | "loop" | "repeat" if at_start && prev != "end" => depth += 1,
                "end" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        match (kind, text.as_str()) {
            (TokenKind::Punct, "(") => parens += 1,
            (TokenKind::Punct, ")") if parens == 0 => {
                p.error_and_bump("unmatched `)`");
                prev = ")".into();
                continue;
            }
            (TokenKind::Punct, ")") => parens -= 1,
            _ => {}
        }
        prev = text;
        p.bump();
    }
    if depth > 0 {
        p.error("expected `END` to close the block before the end of the input");
    }
    if parens > 0 {
        p.error("expected `)` before the end of the statement");
    }
}

/// After a complete query: anything left before the end of the statement is an error, kept in an
/// `ERROR` node so the statement still ends at its `;`.
fn finish_statement(p: &mut Parser<'_>) {
    if p.at_statement_end() {
        return;
    }
    p.error(format!(
        "unexpected `{}`; expected the end of the statement",
        p.current_text()
    ));
    recover_to_statement_end(p);
}

/// Keep every token up to the end of the statement in one `ERROR` node (no new error).
fn recover_to_statement_end(p: &mut Parser<'_>) {
    if p.at_statement_end() {
        return;
    }
    let m = p.start();
    while !p.at_statement_end() {
        p.bump();
    }
    m.complete(p, SyntaxKind::ERROR);
}
