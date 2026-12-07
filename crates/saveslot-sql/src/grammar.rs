//! Statement framing: the part of the grammar that exists before the statement grammars of 11c and
//! 11d. Every statement is an `OPAQUE_STMT`; the framing decides where it ends and reports what is
//! wrong with its shape (unmatched or missing parentheses, unterminated literals).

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

/// A statement runs to the next `;`, except inside a SQL-standard function body
/// (`BEGIN ATOMIC … END`), and ends early at a psql meta-command (`select 1 \gexec`).
fn statement(p: &mut Parser<'_>) {
    let m = p.start();
    let mut parens = 0usize;
    let mut atomic_depth = 0usize;
    let mut prev_begin = false;
    while let Some(kind) = p.current() {
        if kind == TokenKind::MetaCommand || (kind == TokenKind::Semicolon && atomic_depth == 0) {
            break;
        }
        if p.at_unterminated() {
            p.error(match kind {
                TokenKind::String => "unterminated string literal",
                TokenKind::QuotedIdent => "unterminated quoted identifier",
                TokenKind::DollarString => "unterminated dollar-quoted string",
                _ => "unterminated literal",
            });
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
    m.complete(p, SyntaxKind::OPAQUE_STMT);
}
