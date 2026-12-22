//! Structural editing on the CST (Phase 11k): extend selection, fold ranges, comment toggling,
//! line operations, case conversion and the outline. Everything is a pure function from text and
//! offsets to byte ranges or [`TextEdit`]s, so the editor only has to apply them.

use std::ops::Range;

use rowan::{NodeOrToken, TextRange, TextSize};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode, TokenKind, parse, tokenize};

use crate::TextEdit;

fn range_of(r: TextRange) -> Range<usize> {
    usize::from(r.start())..usize::from(r.end())
}

pub(crate) fn is_statement(k: SyntaxKind) -> bool {
    use SyntaxKind::*;
    matches!(
        k,
        OPAQUE_STMT
            | META_STMT
            | DELIMITER_STMT
            | SELECT_STMT
            | INSERT_STMT
            | UPDATE_STMT
            | DELETE_STMT
            | MERGE_STMT
            | CREATE_STMT
            | ALTER_STMT
            | DROP_STMT
            | TRUNCATE_STMT
            | COMMENT_STMT
            | GRANT_STMT
            | TX_STMT
            | SET_STMT
            | SHOW_STMT
            | PRAGMA_STMT
            | ATTACH_STMT
            | BACKUP_STMT
            | RESTORE_STMT
    )
}

/// A node's range without the whitespace and comments the parser attached to its ends.
fn trimmed(text: &str, r: Range<usize>) -> Range<usize> {
    let s = &text[r.clone()];
    let start = r.start + (s.len() - s.trim_start().len());
    let end = r.start + s.trim_end().len();
    if start < end { start..end } else { r }
}

/// The smallest syntax element that strictly contains `sel`: a token first, then its ancestors.
/// Repeating it walks out to the whole script.
pub fn extend_selection(text: &str, dialect: Dialect, sel: Range<usize>) -> Option<Range<usize>> {
    if sel.end > text.len() || !text.is_char_boundary(sel.start) || !text.is_char_boundary(sel.end)
    {
        return None;
    }
    let root = parse(text, dialect).syntax();
    let target = TextRange::new(
        TextSize::try_from(sel.start).ok()?,
        TextSize::try_from(sel.end).ok()?,
    );
    let mut element = root.covering_element(target);
    // A caret between two tokens belongs to the word beside it, not to the space or the comma.
    if sel.is_empty() {
        let at = TextSize::try_from(sel.start).ok()?;
        let beside = match root.token_at_offset(at) {
            rowan::TokenAtOffset::Between(l, r) => {
                let wordy = |t: &saveslot_sql::SyntaxToken| {
                    matches!(
                        t.kind(),
                        SyntaxKind::WORD
                            | SyntaxKind::NUMBER
                            | SyntaxKind::STRING
                            | SyntaxKind::QUOTED_IDENT
                            | SyntaxKind::PARAM
                    )
                };
                // A word beside the caret wins over punctuation; the right one over the left.
                [r.clone(), l.clone()]
                    .into_iter()
                    .find(wordy)
                    .or_else(|| [r, l].into_iter().find(|t| !t.kind().is_trivia()))
            }
            rowan::TokenAtOffset::Single(t) => Some(t).filter(|t| !t.kind().is_trivia()),
            rowan::TokenAtOffset::None => None,
        };
        if let Some(t) = beside {
            element = NodeOrToken::Token(t);
        }
    }
    loop {
        let r = trimmed(text, range_of(element.text_range()));
        if r.start <= sel.start && sel.end <= r.end && r != sel && !text[r.clone()].is_empty() {
            let skip = matches!(&element, NodeOrToken::Token(t)
                if t.kind().is_trivia() && sel.is_empty());
            if !skip {
                return Some(r);
            }
        }
        element = match element {
            NodeOrToken::Node(n) => NodeOrToken::Node(n.parent()?),
            NodeOrToken::Token(t) => NodeOrToken::Node(t.parent()?),
        };
    }
}

/// Byte ranges that can be folded: statements, CTEs, parenthesised subqueries, dollar-quoted
/// bodies and block comments. Only ranges spanning several lines are returned.
/// Blocks, loops and conditions inside PL/pgSQL bodies, to add to [`fold_ranges`].
pub fn plpgsql_folds(a: &crate::Analysis) -> Vec<Range<usize>> {
    crate::plpgsql::folds(a)
}

pub fn fold_ranges(text: &str, dialect: Dialect) -> Vec<Range<usize>> {
    use SyntaxKind::*;
    let root = parse(text, dialect).syntax();
    let mut out = Vec::new();
    for el in root.descendants_with_tokens() {
        let (kind, r) = match &el {
            NodeOrToken::Node(n) => (n.kind(), range_of(n.text_range())),
            NodeOrToken::Token(t) => (t.kind(), range_of(t.text_range())),
        };
        let foldable = is_statement(kind)
            || matches!(
                kind,
                CTE | SUBQUERY_REF | SUBQUERY_EXPR | PAREN_QUERY | DOLLAR_STRING | BLOCK_COMMENT
            );
        if !foldable {
            continue;
        }
        let r = trimmed(text, r);
        if text[r.clone()].contains('\n') {
            out.push(r);
        }
    }
    out.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    out.dedup();
    out
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// The whole lines a selection touches (a selection that ends at a line start excludes that line).
fn touched_lines(text: &str, sel: &Range<usize>) -> Range<usize> {
    let start = line_start(text, sel.start);
    let end_at = if sel.end > sel.start && text[..sel.end].ends_with('\n') {
        sel.end - 1
    } else {
        sel.end
    };
    start..line_end(text, end_at)
}

/// Comment the lines the selection touches with `-- `, or remove the markers when every
/// non-blank line already has one.
pub fn toggle_line_comment(text: &str, sel: Range<usize>) -> TextEdit {
    let span = touched_lines(text, &sel);
    let block = &text[span.clone()];
    let lines: Vec<&str> = block.split('\n').collect();
    let all_commented = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.trim_start().starts_with("--"));
    let any_content = lines.iter().any(|l| !l.trim().is_empty());
    let indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let new: Vec<String> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                (*l).to_owned()
            } else if all_commented && any_content {
                let at = l.len() - l.trim_start().len();
                let rest = &l[at..];
                let rest = rest.strip_prefix("--").unwrap_or(rest);
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                format!("{}{rest}", &l[..at])
            } else {
                format!("{}-- {}", &l[..indent], &l[indent..])
            }
        })
        .collect();
    TextEdit {
        range: span,
        text: new.join("\n"),
    }
}

/// Wrap the selection in `/* … */`, or unwrap it when it already is one (also when the caret is
/// inside a block comment and nothing is selected).
pub fn toggle_block_comment(text: &str, dialect: Dialect, sel: Range<usize>) -> TextEdit {
    let root = parse(text, dialect).syntax();
    for el in root.descendants_with_tokens() {
        if let NodeOrToken::Token(t) = el
            && t.kind() == SyntaxKind::BLOCK_COMMENT
        {
            let r = range_of(t.text_range());
            if r.start <= sel.start && sel.end <= r.end {
                let body = &text[r.clone()];
                let inner = body
                    .strip_prefix("/*")
                    .and_then(|b| b.strip_suffix("*/"))
                    .unwrap_or(body);
                return TextEdit {
                    range: r,
                    text: inner
                        .strip_prefix(' ')
                        .unwrap_or(inner)
                        .trim_end()
                        .to_owned(),
                };
            }
        }
    }
    let target = if sel.is_empty() {
        let span = touched_lines(text, &sel);
        span.start..span.end
    } else {
        sel
    };
    TextEdit {
        text: format!("/* {} */", &text[target.clone()]),
        range: target,
    }
}

/// Copy the lines the selection touches below themselves. Returns the edit and the offset where
/// the copy starts (the caret goes there).
pub fn duplicate_lines(text: &str, sel: Range<usize>) -> (TextEdit, usize) {
    let span = touched_lines(text, &sel);
    let block = &text[span.clone()];
    (
        TextEdit {
            range: span.end..span.end,
            text: format!("\n{block}"),
        },
        span.end + 1 + (sel.start - span.start).min(block.len()),
    )
}

/// Join the selected lines (or the caret's line with the next) into one, single-spaced.
pub fn join_lines(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let mut span = touched_lines(text, &sel);
    if !text[span.clone()].contains('\n') {
        if span.end >= text.len() {
            return None;
        }
        span.end = line_end(text, span.end + 1);
    }
    let joined = text[span.clone()]
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Some(TextEdit {
        range: span,
        text: joined,
    })
}

/// Swap the statement at `offset` with its neighbour above or below. Returns the edit and the
/// byte range the moved statement occupies afterwards.
pub fn move_statement(
    text: &str,
    dialect: Dialect,
    offset: usize,
    up: bool,
) -> Option<(TextEdit, Range<usize>)> {
    let root = parse(text, dialect).syntax();
    let stmts: Vec<Range<usize>> = root
        .children()
        .filter(|n| is_statement(n.kind()))
        .map(|n| statement_span(text, &n))
        .collect();
    let i = stmts
        .iter()
        .position(|r| r.start <= offset && offset <= r.end)
        .or_else(|| stmts.iter().position(|r| r.start >= offset))?;
    let j = if up { i.checked_sub(1)? } else { i + 1 };
    let (a, b) = (stmts.get(i.min(j))?.clone(), stmts.get(i.max(j))?.clone());
    let between = &text[a.end..b.start];
    let swapped = format!("{}{between}{}", &text[b.clone()], &text[a.clone()]);
    let moved = if up {
        a.start..a.start + (b.end - b.start)
    } else {
        a.start + (b.end - b.start) + between.len()..a.start + swapped.len()
    };
    Some((
        TextEdit {
            range: a.start..b.end,
            text: swapped,
        },
        moved,
    ))
}

/// A statement's own text: without the leading comments and whitespace.
pub(crate) fn statement_span(text: &str, node: &SyntaxNode) -> Range<usize> {
    let r = trimmed(text, range_of(node.text_range()));
    let first_real = node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| !t.kind().is_trivia())
        .map_or(r.start, |t| usize::from(t.text_range().start()));
    // The `;` is a sibling of the statement node; moving a statement must take it along.
    let rest = &text[r.end..];
    let gap = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let end = if rest[gap..].starts_with(';') {
        r.end + gap + 1
    } else {
        r.end
    };
    first_real.max(r.start)..end
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    /// Upper unless everything is already upper.
    Toggle,
}

/// Change the case of the words in `range`; strings, quoted identifiers and dollar-quoted bodies
/// keep their text.
pub fn convert_case(text: &str, range: Range<usize>, mode: CaseMode) -> Option<TextEdit> {
    if range.end > text.len() || !text.is_char_boundary(range.start) {
        return None;
    }
    let slice = text.get(range.clone())?;
    let upper = match mode {
        CaseMode::Upper => true,
        CaseMode::Lower => false,
        CaseMode::Toggle => slice.chars().any(char::is_lowercase),
    };
    let mut out = String::with_capacity(slice.len());
    let mut at = 0;
    for t in tokenize(slice) {
        out.push_str(&slice[at..t.range.start]);
        let part = &slice[t.range.clone()];
        let keep = matches!(
            t.kind,
            TokenKind::String
                | TokenKind::QuotedIdent
                | TokenKind::DollarString
                | TokenKind::LineComment
                | TokenKind::BlockComment
        );
        out.push_str(&match (keep, upper) {
            (true, _) => part.to_owned(),
            (false, true) => part.to_uppercase(),
            (false, false) => part.to_lowercase(),
        });
        at = t.range.end;
    }
    out.push_str(&slice[at..]);
    (out != slice).then_some(TextEdit { range, text: out })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineKind {
    Statement,
    Cte,
    Subquery,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub label: String,
    pub kind: OutlineKind,
    pub range: Range<usize>,
    pub children: Vec<OutlineItem>,
}

impl OutlineItem {
    /// The deepest item whose range holds `offset`.
    pub fn deepest_at(&self, offset: usize) -> Option<&OutlineItem> {
        if !(self.range.start <= offset && offset <= self.range.end) {
            return None;
        }
        self.children
            .iter()
            .find_map(|c| c.deepest_at(offset))
            .or(Some(self))
    }
}

/// Statements, with their CTEs and subqueries nested below.
pub fn outline(text: &str, dialect: Dialect) -> Vec<OutlineItem> {
    let root = parse(text, dialect).syntax();
    root.children()
        .filter(|n| is_statement(n.kind()))
        .map(|n| item(text, &n, OutlineKind::Statement))
        .collect()
}

fn item(text: &str, node: &SyntaxNode, kind: OutlineKind) -> OutlineItem {
    let range = if kind == OutlineKind::Statement {
        statement_span(text, node)
    } else {
        trimmed(text, range_of(node.text_range()))
    };
    let label = match kind {
        OutlineKind::Statement => statement_label(node),
        OutlineKind::Cte => node
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| !t.kind().is_trivia())
            .map_or_else(|| "with".to_owned(), |t| t.text().to_owned()),
        OutlineKind::Subquery => "subquery".to_owned(),
    };
    let mut children = Vec::new();
    collect_children(text, node, &mut children);
    OutlineItem {
        label,
        kind,
        range,
        children,
    }
}

fn collect_children(text: &str, node: &SyntaxNode, out: &mut Vec<OutlineItem>) {
    for child in node.children() {
        match child.kind() {
            SyntaxKind::CTE => out.push(item(text, &child, OutlineKind::Cte)),
            SyntaxKind::SUBQUERY_REF | SyntaxKind::SUBQUERY_EXPR | SyntaxKind::PAREN_QUERY => {
                out.push(item(text, &child, OutlineKind::Subquery));
            }
            _ => collect_children(text, &child, out),
        }
    }
}

fn statement_label(node: &SyntaxNode) -> String {
    let words: Vec<String> = node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| !t.kind().is_trivia())
        .take(6)
        .map(|t| t.text().to_owned())
        .collect();
    let label = words.join(" ");
    let mut cut = label.chars().take(48).collect::<String>();
    if cut.len() < label.len() {
        cut.push('…');
    }
    cut
}

/// The query inside the innermost subquery or `WITH` body that holds `offset`, without its
/// parentheses, so it can be run on its own. `None` outside any subquery.
pub fn inner_query_at(text: &str, dialect: Dialect, offset: usize) -> Option<Range<usize>> {
    let item = outline(text, dialect)
        .iter()
        .find_map(|s| s.deepest_at(offset).cloned())
        .filter(|i| i.kind != OutlineKind::Statement)?;
    let slice = text.get(item.range.clone())?;
    let tokens: Vec<_> = tokenize(slice)
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let is = |i: usize, s: &str| {
        tokens.get(i).is_some_and(|t| {
            t.range.len() == s.len() && slice[t.range.clone()].eq_ignore_ascii_case(s)
        })
    };
    // A `WITH` item may list columns first: the body follows `AS`.
    let open = if item.kind == OutlineKind::Cte {
        (0..tokens.len()).find(|&i| is(i, "as") && is(i + 1, "("))? + 1
    } else {
        (0..tokens.len()).find(|&i| is(i, "("))?
    };
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        if is(i, "(") {
            depth += 1;
        } else if is(i, ")") {
            depth -= 1;
            if depth == 0 {
                let inner = tokens[open].range.end..t.range.start;
                let body = &slice[inner.clone()];
                let start = inner.start + (body.len() - body.trim_start().len());
                let end = inner.start + body.trim_end().len();
                return (start < end).then(|| item.range.start + start..item.range.start + end);
            }
        }
    }
    None
}
