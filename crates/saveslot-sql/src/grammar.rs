//! The grammar. Queries (11c) have a real grammar; every other statement is an `OPAQUE_STMT` until
//! its grammar lands (11d). The framing decides where a statement ends in either case: at the next
//! `;`, except inside a SQL-standard function body, and at a psql meta-command.

mod expr;
mod select;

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

fn meta_statement(p: &mut Parser<'_>) {
    let m = p.start();
    p.bump();
    m.complete(p, SyntaxKind::META_STMT);
}

fn statement(p: &mut Parser<'_>) {
    if select::starts_query(p, 0) {
        select::query(p, true);
    } else {
        let m = p.start();
        skip_statement(p);
        m.complete(p, SyntaxKind::OPAQUE_STMT);
    }
}

/// Consume the rest of a statement without a grammar, reporting only what is wrong with its shape
/// (unmatched or missing parentheses; unterminated literals are reported by the parser).
fn skip_statement(p: &mut Parser<'_>) {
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
            } else if prev_begin && p.at_keyword("atomic") {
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
