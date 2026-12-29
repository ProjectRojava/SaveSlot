//! From the syntax tree to a [`Doc`]. The tree is walked in token order and every token is emitted
//! exactly once, so the layout can only change whitespace and the case of words (the caller
//! checks that too). Structure comes from the node kinds: clauses start lines, lists break one item
//! per line, parentheses group; anything not modelled is laid out inline.

use rowan::NodeOrToken;
use saveslot_sql::{SyntaxElement, SyntaxKind as K, SyntaxNode, SyntaxToken, is_name};

use super::doc::Doc;
use super::style::{Case, CommaPosition, FormatStyle, OperatorPosition};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Word,
    Keyword,
    /// A function or type name directly followed by `(`.
    FuncName,
    Open,
    OpenBracket,
    Close,
    Comma,
    Dot,
    Cast,
    Semi,
    Op,
    PrefixOp,
}

struct Last {
    text: String,
    role: Role,
    end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    None,
    Soft,
    Line,
    Fill,
}

/// What follows a comma between the items of a parenthesised list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Brk {
    Line,
    Hard,
    Fill,
}

enum FrameKind {
    Concat,
    Group(Option<bool>),
    Indent,
}

struct Frame {
    kind: FrameKind,
    items: Vec<Doc>,
}

/// Words that start or continue statements the grammar only models loosely (DDL, session,
/// transaction): they are keywords even where the reserved-word list does not say so.
const LOOSE_KEYWORDS: &[&str] = &[
    "add",
    "always",
    "alter",
    "begin",
    "cascade",
    "check",
    "column",
    "comment",
    "commit",
    "concurrently",
    "constraint",
    "create",
    "default",
    "delete",
    "domain",
    "drop",
    "end",
    "exists",
    "extension",
    "foreign",
    "function",
    "generated",
    "grant",
    "identity",
    "if",
    "include",
    "index",
    "is",
    "key",
    "language",
    "materialized",
    "no",
    "null",
    "on",
    "only",
    "owner",
    "primary",
    "references",
    "release",
    "rename",
    "reset",
    "restrict",
    "returns",
    "revoke",
    "rollback",
    "savepoint",
    "schema",
    "sequence",
    "set",
    "show",
    "start",
    "table",
    "temp",
    "temporary",
    "to",
    "transaction",
    "trigger",
    "truncate",
    "type",
    "unique",
    "unlogged",
    "update",
    "using",
    "view",
    "work",
];

/// Characters whose neighbours must stay where they are when they touch in the source: parameter
/// syntaxes (`:name`, `${x}`, `?1`) are only tokens when the host enables them.
const FRAGILE: &[&str] = &[":", "$", "{", "}", "?", "\\"];

pub(super) struct Builder<'s> {
    style: &'s FormatStyle,
    frames: Vec<Frame>,
    last: Option<Last>,
    pending: Pending,
    at_line_start: bool,
    loose: bool,
}

fn is_ws(e: &SyntaxElement) -> bool {
    matches!(e, NodeOrToken::Token(t) if t.kind() == K::WHITESPACE)
}

fn is_punct(t: &SyntaxToken, s: &str) -> bool {
    t.kind() == K::PUNCT && t.text() == s
}

fn children(n: &SyntaxNode) -> Vec<SyntaxElement> {
    n.children_with_tokens().filter(|e| !is_ws(e)).collect()
}

/// The index of the `)` matching the `(` at `open`.
fn matching(elems: &[SyntaxElement], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, e) in elems.iter().enumerate().skip(open) {
        if let NodeOrToken::Token(t) = e {
            if is_punct(t, "(") {
                depth += 1;
            } else if is_punct(t, ")") {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn bool_op(n: &SyntaxNode) -> Option<String> {
    if n.kind() != K::BIN_EXPR {
        return None;
    }
    n.children_with_tokens().find_map(|e| match e {
        NodeOrToken::Token(t) if t.kind() == K::WORD => {
            let w = t.text().to_ascii_lowercase();
            matches!(w.as_str(), "and" | "or").then_some(w)
        }
        _ => None,
    })
}

enum Seg {
    Elem(SyntaxElement),
    Op(SyntaxToken),
}

fn flatten(n: &SyntaxNode, op: &str, out: &mut Vec<Seg>) {
    for e in children(n) {
        match e {
            NodeOrToken::Node(c) if bool_op(&c).as_deref() == Some(op) => flatten(&c, op, out),
            NodeOrToken::Token(t) if t.kind() == K::WORD && t.text().eq_ignore_ascii_case(op) => {
                out.push(Seg::Op(t));
            }
            other => out.push(Seg::Elem(other)),
        }
    }
}

fn apply_case(case: Case, text: &str) -> String {
    match case {
        Case::Upper => text.to_uppercase(),
        Case::Lower => text.to_lowercase(),
        Case::Preserve => text.to_owned(),
    }
}

fn needs_space(last: &Last, role: Role) -> bool {
    use Role::*;
    if matches!(last.role, Op | PrefixOp) && matches!(role, Op | PrefixOp) {
        // `- -1` must not become the comment `--1`.
        return true;
    }
    !matches!(
        (last.role, role),
        (_, Comma | Close | Semi | Dot | Cast)
            | (Open | OpenBracket | Dot | Cast | PrefixOp, _)
            | (_, OpenBracket)
            | (FuncName, Open)
    )
}

/// Takes away the breaks at the end, where an item that is not written yet would follow. A forced
/// one stays: it ends a line comment.
fn trim_end(doc: &mut Doc) {
    match doc {
        Doc::Concat(items) => {
            while let Some(last) = items.last_mut() {
                trim_end(last);
                match last {
                    Doc::Line | Doc::FillLine | Doc::Soft => {}
                    Doc::Concat(inner) if inner.is_empty() => {}
                    _ => break,
                }
                items.pop();
            }
        }
        Doc::Group(inner, _) | Doc::Indent(inner) => trim_end(inner),
        _ => {}
    }
}

impl<'s> Builder<'s> {
    pub fn new(style: &'s FormatStyle) -> Self {
        Builder {
            style,
            frames: vec![Frame {
                kind: FrameKind::Concat,
                items: Vec::new(),
            }],
            last: None,
            pending: Pending::None,
            at_line_start: true,
            loose: false,
        }
    }

    /// Lay out one statement node.
    pub fn statement(mut self, n: &SyntaxNode) -> Doc {
        match n.kind() {
            K::SELECT_STMT => self.select_stmt(n, 0),
            K::INSERT_STMT | K::UPDATE_STMT | K::DELETE_STMT | K::MERGE_STMT => self.dml(n, 0),
            K::OPAQUE_STMT | K::META_STMT | K::DELIMITER_STMT | K::ERROR => self.verbatim(n),
            _ => {
                self.loose = true;
                self.inline(n, 0);
            }
        }
        self.finish()
    }

    fn finish(mut self) -> Doc {
        self.flush();
        while self.frames.len() > 1 {
            self.close();
        }
        let root = self.frames.pop().map(|f| f.items).unwrap_or_default();
        let mut doc = Doc::Concat(root);
        trim_end(&mut doc);
        doc
    }

    // ---- sink ----

    fn top(&mut self) -> &mut Frame {
        self.frames
            .last_mut()
            .expect("the root frame is never popped")
    }

    fn push(&mut self, d: Doc) {
        self.top().items.push(d);
    }

    fn flush(&mut self) {
        match std::mem::replace(&mut self.pending, Pending::None) {
            Pending::Line => self.push(Doc::Line),
            Pending::Fill => self.push(Doc::FillLine),
            Pending::Soft => self.push(Doc::Soft),
            Pending::None => {}
        }
    }

    fn open(&mut self, kind: FrameKind) {
        self.frames.push(Frame {
            kind,
            items: Vec::new(),
        });
    }

    fn close(&mut self) {
        self.flush();
        if self.frames.len() < 2 {
            return;
        }
        let Some(mut frame) = self.frames.pop() else {
            return;
        };
        // The break that ends a comment belongs outside, or what follows would be indented too.
        let ends_line = matches!(frame.items.last(), Some(Doc::Hard));
        if ends_line {
            frame.items.pop();
        }
        let body = Doc::Concat(frame.items);
        let doc = match frame.kind {
            FrameKind::Concat => body,
            FrameKind::Group(force) => Doc::Group(Box::new(body), force),
            FrameKind::Indent => Doc::Indent(Box::new(body)),
        };
        self.push(doc);
        if ends_line {
            self.push(Doc::Hard);
        }
    }

    fn line(&mut self) {
        if !self.at_line_start {
            self.pending = Pending::Line;
        }
        self.last = None;
    }

    fn fill_line(&mut self) {
        if !self.at_line_start {
            self.pending = Pending::Fill;
        }
        self.last = None;
    }

    fn soft(&mut self) {
        if !self.at_line_start && self.pending == Pending::None {
            self.pending = Pending::Soft;
        }
        self.last = None;
    }

    fn hard(&mut self) {
        self.pending = Pending::None;
        if !self.at_line_start {
            self.push(Doc::Hard);
        }
        self.at_line_start = true;
        self.last = None;
    }

    fn sep(&mut self, depth: usize) {
        if depth == 0 {
            self.hard();
        } else {
            self.line();
        }
    }

    /// Run `f` into a separate doc, leaving the sink as it was.
    fn capture(&mut self, f: impl FnOnce(&mut Self)) -> Doc {
        let saved = (self.last.take(), self.pending, self.at_line_start);
        self.pending = Pending::None;
        self.at_line_start = true;
        self.open(FrameKind::Concat);
        f(self);
        self.flush();
        let items = self.frames.pop().map(|f| f.items).unwrap_or_default();
        (self.last, self.pending, self.at_line_start) = saved;
        Doc::Concat(items)
    }

    fn token(&mut self, tok: &SyntaxToken, role: Role, cased: String) {
        let start = usize::from(tok.text_range().start());
        let end = usize::from(tok.text_range().end());
        let original = tok.text();
        let tight = self.last.as_ref().is_some_and(|l| {
            l.end == start && (FRAGILE.contains(&l.text.as_str()) || FRAGILE.contains(&original))
        });
        let text = if tight { original.to_owned() } else { cased };
        let space = !tight && self.last.as_ref().is_some_and(|l| needs_space(l, role));
        if space {
            self.push(Doc::text(" "));
        }
        self.flush();
        self.push(if text.contains('\n') {
            Doc::Verbatim(text.clone())
        } else {
            Doc::Text(text.clone())
        });
        self.last = Some(Last { text, role, end });
        self.at_line_start = false;
    }

    // ---- tokens ----

    fn emit(&mut self, tok: &SyntaxToken) {
        let text = tok.text();
        match tok.kind() {
            K::WHITESPACE => {}
            K::LINE_COMMENT | K::BLOCK_COMMENT => self.comment(tok),
            K::WORD => {
                let (role, cased) = self.word(tok);
                self.token(tok, role, cased);
            }
            K::SEMICOLON => self.token(tok, Role::Semi, text.to_owned()),
            K::PUNCT => {
                let role = match text {
                    "," => Role::Comma,
                    "(" => Role::Open,
                    ")" | "]" => Role::Close,
                    "[" => Role::OpenBracket,
                    "." => Role::Dot,
                    "::" | ":::" | ":" => Role::Cast,
                    "{" | "}" => Role::Word,
                    _ => Role::Op,
                };
                self.token(tok, role, text.to_owned());
            }
            K::OPERATOR => {
                let parent = tok.parent().map(|p| p.kind());
                let role = match parent {
                    Some(K::STAR_EXPR) => Role::Word,
                    Some(K::PREFIX_EXPR) if tok.prev_sibling_or_token().is_none() => Role::PrefixOp,
                    _ => Role::Op,
                };
                self.token(tok, role, text.to_owned());
            }
            K::QUOTED_IDENT if self.is_function_name(tok) => {
                self.token(tok, Role::FuncName, text.to_owned());
            }
            _ => self.token(tok, Role::Word, text.to_owned()),
        }
    }

    fn comment(&mut self, tok: &SyntaxToken) {
        let own_line = tok
            .prev_token()
            .is_none_or(|p| p.kind() == K::WHITESPACE && p.text().contains('\n'));
        let is_line = tok.kind() == K::LINE_COMMENT;
        let text = tok.text().to_owned();
        let doc = if text.contains('\n') {
            Doc::Verbatim(text.clone())
        } else {
            Doc::Text(text.clone())
        };
        let end = usize::from(tok.text_range().end());
        let newline_after = tok
            .next_token()
            .is_none_or(|n| n.kind() == K::WHITESPACE && n.text().contains('\n'));
        // The break after a comma or bracket is there already, but this belongs in front of it.
        let ends_line = !own_line && self.at_line_start && (is_line || newline_after);
        if ends_line && matches!(self.top().items.last(), Some(Doc::Hard)) {
            self.top().items.pop();
            self.push(Doc::text(" "));
            self.push(doc);
            self.at_line_start = false;
            self.hard();
        } else if own_line {
            self.pending = Pending::None;
            if !self.at_line_start {
                self.hard();
            }
            self.push(doc);
            self.at_line_start = false;
            if is_line || newline_after {
                self.hard();
            } else {
                self.last = Some(Last {
                    text,
                    role: Role::Word,
                    end,
                });
            }
        } else {
            let pending = std::mem::replace(&mut self.pending, Pending::None);
            if !self.at_line_start {
                self.push(Doc::text(" "));
            }
            self.push(doc);
            self.at_line_start = false;
            if is_line {
                self.hard();
            } else {
                self.pending = pending;
                self.last = Some(Last {
                    text,
                    role: Role::Word,
                    end,
                });
            }
        }
    }

    fn is_function_name(&self, tok: &SyntaxToken) -> bool {
        let Some(parent) = tok.parent() else {
            return false;
        };
        match parent.kind() {
            K::COLUMN_REF => {
                let is_name_of_call = parent.parent().is_some_and(|p| {
                    p.kind() == K::FUNC_CALL && p.first_child().is_some_and(|c| c == parent)
                });
                let last_token = parent
                    .children_with_tokens()
                    .filter_map(NodeOrToken::into_token)
                    .filter(|t| !t.kind().is_trivia())
                    .last();
                is_name_of_call && last_token.as_ref() == Some(tok)
            }
            K::TYPE_NAME => {
                std::iter::successors(tok.next_sibling_or_token(), |e| e.next_sibling_or_token())
                    .find(|e| !e.kind().is_trivia())
                    .is_some_and(|e| matches!(e, NodeOrToken::Token(t) if is_punct(&t, "(")))
            }
            _ => false,
        }
    }

    fn word(&self, tok: &SyntaxToken) -> (Role, String) {
        let text = tok.text();
        if self.is_function_name(tok) {
            return (Role::FuncName, apply_case(self.style.function_case, text));
        }
        if self.is_keyword(tok) {
            (Role::Keyword, apply_case(self.style.keyword_case, text))
        } else if self.loose_call(tok) {
            (Role::FuncName, apply_case(self.style.function_case, text))
        } else {
            (Role::Word, apply_case(self.style.identifier_case, text))
        }
    }

    /// In statements the grammar only models loosely, `name(` written without a space is a call.
    fn loose_call(&self, tok: &SyntaxToken) -> bool {
        let loose_parent = self.loose
            || matches!(
                tok.parent().map(|p| p.kind()),
                Some(K::COLUMN_DEF | K::TABLE_CONSTRAINT)
            );
        loose_parent && tok.next_token().is_some_and(|n| is_punct(&n, "("))
    }

    fn is_keyword(&self, tok: &SyntaxToken) -> bool {
        let lower = tok.text().to_ascii_lowercase();
        let first_word = || {
            !std::iter::successors(tok.prev_sibling_or_token(), |e| e.prev_sibling_or_token())
                .any(|e| matches!(e.kind(), K::WORD | K::QUOTED_IDENT))
        };
        match tok.parent().map(|p| p.kind()) {
            Some(
                K::COLUMN_REF
                | K::TARGET_REF
                | K::COLUMN_LIST
                | K::TYPE_NAME
                | K::FIELD_EXPR
                | K::PARAM_REF,
            ) => false,
            Some(K::TABLE_REF | K::FUNC_TABLE_REF | K::PAREN_TABLE_REF) => {
                matches!(
                    lower.as_str(),
                    "only" | "lateral" | "tablesample" | "with" | "ordinality"
                )
            }
            Some(K::ALIAS) => {
                lower == "as"
                    && std::iter::successors(tok.next_sibling_or_token(), |e| {
                        e.next_sibling_or_token()
                    })
                    .any(|e| matches!(e.kind(), K::WORD | K::QUOTED_IDENT))
            }
            Some(K::CTE | K::WINDOW_DEF) => !first_word(),
            Some(K::COLUMN_DEF) => {
                !first_word() && (!is_name(tok.text()) || LOOSE_KEYWORDS.contains(&lower.as_str()))
            }
            Some(K::OVER_CLAUSE) => lower == "over",
            _ if self.loose => !is_name(tok.text()) || LOOSE_KEYWORDS.contains(&lower.as_str()),
            _ => true,
        }
    }

    fn verbatim(&mut self, n: &SyntaxNode) {
        let mut text = n.text().to_string();
        let end = usize::from(n.text_range().end());
        if self.last.is_some() {
            // Inside a statement: keep the neighbours apart, whatever the region starts with.
            text = text.trim().to_owned();
            self.push(Doc::text(" "));
        }
        self.flush();
        self.push(Doc::Verbatim(text));
        self.last = Some(Last {
            text: String::new(),
            role: Role::Word,
            end,
        });
        self.at_line_start = false;
    }

    // ---- nodes ----

    fn inline(&mut self, n: &SyntaxNode, depth: usize) {
        let elems = children(n);
        self.elems(&elems, depth, None);
    }

    /// `comma_break`: what follows a comma at this level (a list inside parentheses).
    fn elems(&mut self, elems: &[SyntaxElement], depth: usize, comma_break: Option<Brk>) {
        let mut i = 0;
        while i < elems.len() {
            match &elems[i] {
                NodeOrToken::Node(c) => self.node(c, depth),
                NodeOrToken::Token(t) if is_punct(t, "(") => {
                    if let Some(j) = matching(elems, i) {
                        self.paren(&elems[i..=j], depth);
                        i = j + 1;
                        continue;
                    }
                    self.emit(t);
                }
                NodeOrToken::Token(t) if is_punct(t, ",") && comma_break.is_some() => {
                    self.emit(t);
                    match comma_break {
                        Some(Brk::Hard) => self.hard(),
                        Some(Brk::Fill) => self.fill_line(),
                        _ => self.line(),
                    }
                }
                NodeOrToken::Token(t) => self.emit(t),
            }
            i += 1;
        }
    }

    fn paren(&mut self, elems: &[SyntaxElement], depth: usize) {
        let (NodeOrToken::Token(open), Some(NodeOrToken::Token(close))) = (&elems[0], elems.last())
        else {
            return;
        };
        let inner = &elems[1..elems.len() - 1];
        if inner.is_empty() {
            self.emit(open);
            self.emit(close);
            return;
        }
        let kinds = |k: &[K]| {
            inner
                .iter()
                .any(|e| matches!(e, NodeOrToken::Node(n) if k.contains(&n.kind())))
        };
        if kinds(&[K::COLUMN_DEF, K::TABLE_CONSTRAINT]) {
            self.open(FrameKind::Concat);
            self.emit(open);
            self.open(FrameKind::Indent);
            self.hard();
            self.elems(inner, depth, Some(Brk::Hard));
            self.close();
            self.hard();
            self.emit(close);
            self.close();
            return;
        }
        let query = kinds(&[
            K::SELECT_STMT,
            K::INSERT_STMT,
            K::UPDATE_STMT,
            K::DELETE_STMT,
        ]);
        self.open(FrameKind::Group(None));
        self.emit(open);
        self.open(FrameKind::Indent);
        self.soft();
        let fill = inner
            .iter()
            .filter(|e| matches!(e, NodeOrToken::Node(_)))
            .all(|e| matches!(e, NodeOrToken::Node(n) if n.kind() == K::LITERAL))
            && inner.len() >= 11;
        let brk = if fill { Brk::Fill } else { Brk::Line };
        self.elems(inner, depth + usize::from(query), Some(brk));
        self.close();
        self.soft();
        self.emit(close);
        self.close();
    }

    fn node(&mut self, n: &SyntaxNode, depth: usize) {
        match n.kind() {
            K::SELECT_STMT => self.select_stmt(n, depth),
            K::SELECT_CORE => self.core(n, depth),
            K::SET_OP => self.set_op(n, depth),
            K::VALUES_CLAUSE => self.list_clause(n, 1, self.style.values.force(), depth),
            K::INSERT_STMT | K::UPDATE_STMT | K::DELETE_STMT | K::MERGE_STMT => {
                self.dml(n, depth);
            }
            K::OPAQUE_STMT | K::META_STMT | K::DELIMITER_STMT | K::ERROR => self.verbatim(n),
            K::BIN_EXPR if bool_op(n).is_some() => {
                self.open(FrameKind::Group(None));
                self.chain(n);
                self.close();
            }
            K::CASE_EXPR => self.case(n, depth),
            K::JOIN_CLAUSE => self.source_item(n, depth),
            K::SET_CLAUSE => self.list_clause(n, 1, None, depth),
            _ => self.inline(n, depth),
        }
    }

    fn select_stmt(&mut self, n: &SyntaxNode, depth: usize) {
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) => match c.kind() {
                    K::WITH_CLAUSE => {
                        self.with_clause(&c);
                        // Nothing follows while the statement is still being written.
                        if c.text_range().end() < n.text_range().end() {
                            self.sep(depth);
                        }
                    }
                    K::ORDER_BY_CLAUSE => {
                        self.sep(depth);
                        self.list_clause(&c, 2, None, depth);
                    }
                    K::LIMIT_CLAUSE | K::OFFSET_CLAUSE | K::FETCH_CLAUSE | K::LOCKING_CLAUSE => {
                        self.sep(depth);
                        self.inline(&c, depth);
                    }
                    _ => self.node(&c, depth),
                },
                NodeOrToken::Token(t) => self.emit(&t),
            }
        }
    }

    fn with_clause(&mut self, n: &SyntaxNode) {
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) if c.kind() == K::CTE => self.cte(&c),
                NodeOrToken::Node(c) => self.node(&c, 0),
                NodeOrToken::Token(t) if is_punct(&t, ",") => {
                    self.emit(&t);
                    self.hard();
                }
                NodeOrToken::Token(t) => self.emit(&t),
            }
        }
    }

    fn cte(&mut self, n: &SyntaxNode) {
        let elems = children(n);
        let mut i = 0;
        while i < elems.len() {
            if let NodeOrToken::Token(open) = &elems[i]
                && is_punct(open, "(")
                && let Some(j) = matching(&elems, i)
                && elems[i + 1..j].iter().any(|e| {
                    matches!(e, NodeOrToken::Node(c) if matches!(c.kind(),
                        K::SELECT_STMT | K::INSERT_STMT | K::UPDATE_STMT | K::DELETE_STMT))
                })
                && let NodeOrToken::Token(close) = &elems[j]
            {
                self.emit(open);
                self.open(FrameKind::Indent);
                self.hard();
                for e in &elems[i + 1..j] {
                    match e {
                        NodeOrToken::Node(c) => self.node(c, 0),
                        NodeOrToken::Token(t) => self.emit(t),
                    }
                }
                self.close();
                self.hard();
                self.emit(close);
                i = j + 1;
                continue;
            }
            match &elems[i] {
                NodeOrToken::Node(c) => self.node(c, 0),
                NodeOrToken::Token(t) => self.emit(t),
            }
            i += 1;
        }
    }

    fn core(&mut self, n: &SyntaxNode, depth: usize) {
        for e in children(n) {
            match e {
                NodeOrToken::Token(t) => self.emit(&t),
                NodeOrToken::Node(c) => match c.kind() {
                    K::SELECT_CLAUSE => {
                        self.list_clause(&c, 0, self.style.select_list.force(), depth)
                    }
                    K::FROM_CLAUSE => {
                        self.sep(depth);
                        self.source_clause(&c, depth);
                    }
                    K::WHERE_CLAUSE | K::HAVING_CLAUSE => {
                        self.sep(depth);
                        self.cond_clause(&c, depth);
                    }
                    K::GROUP_BY_CLAUSE => {
                        self.sep(depth);
                        self.list_clause(&c, 2, None, depth);
                    }
                    K::INTO_CLAUSE | K::WINDOW_CLAUSE => {
                        self.sep(depth);
                        self.inline(&c, depth);
                    }
                    _ => self.node(&c, depth),
                },
            }
        }
    }

    fn set_op(&mut self, n: &SyntaxNode, depth: usize) {
        let mut seen_left = false;
        let mut in_words = false;
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) => {
                    if seen_left && in_words {
                        self.sep(depth);
                        in_words = false;
                    }
                    self.node(&c, depth);
                    seen_left = true;
                }
                NodeOrToken::Token(t) => {
                    if seen_left && !in_words {
                        self.sep(depth);
                        in_words = true;
                    }
                    self.emit(&t);
                }
            }
        }
    }

    fn dml(&mut self, n: &SyntaxNode, depth: usize) {
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) => match c.kind() {
                    K::WITH_CLAUSE => {
                        self.with_clause(&c);
                        // Nothing follows while the statement is still being written.
                        if c.text_range().end() < n.text_range().end() {
                            self.sep(depth);
                        }
                    }
                    K::SET_CLAUSE | K::RETURNING_CLAUSE => {
                        self.sep(depth);
                        self.list_clause(&c, 1, None, depth);
                    }
                    K::FROM_CLAUSE | K::USING_CLAUSE => {
                        self.sep(depth);
                        self.source_clause(&c, depth);
                    }
                    K::WHERE_CLAUSE => {
                        self.sep(depth);
                        self.cond_clause(&c, depth);
                    }
                    K::SELECT_STMT | K::ON_CONFLICT_CLAUSE | K::MERGE_WHEN => {
                        self.sep(depth);
                        self.node(&c, depth);
                    }
                    _ => self.node(&c, depth),
                },
                NodeOrToken::Token(t) => self.emit(&t),
            }
        }
    }

    /// `KEYWORD` then the items, one per line when they do not fit.
    fn list_clause(&mut self, n: &SyntaxNode, keywords: usize, wrap: Option<bool>, depth: usize) {
        let elems = children(n);
        let mut i = 0;
        while i < keywords && matches!(elems.get(i), Some(NodeOrToken::Token(_))) {
            if let Some(NodeOrToken::Token(t)) = elems.get(i) {
                self.emit(t);
            }
            i += 1;
        }
        let rest = &elems[i..];
        let align = match n.kind() {
            K::SELECT_CLAUSE => self.style.align_aliases,
            K::SET_CLAUSE => self.style.align_set_equals,
            _ => false,
        };
        let force = if align && self.can_align(rest) {
            Some(true)
        } else {
            wrap
        };
        self.open(FrameKind::Group(force));
        self.open(FrameKind::Indent);
        self.line();
        if align && force == Some(true) && self.can_align(rest) {
            self.aligned_items(rest, n.kind() == K::SET_CLAUSE, depth);
        } else {
            self.items(rest, depth);
        }
        self.close();
        self.close();
    }

    fn items(&mut self, rest: &[SyntaxElement], depth: usize) {
        for e in rest {
            match e {
                NodeOrToken::Node(c) => self.node(c, depth),
                NodeOrToken::Token(t) if is_punct(t, ",") => self.comma(t),
                NodeOrToken::Token(t) => self.emit(t),
            }
        }
    }

    fn comma(&mut self, t: &SyntaxToken) {
        match self.style.comma_position {
            CommaPosition::Trailing => {
                self.emit(t);
                self.line();
            }
            CommaPosition::Leading => {
                self.line();
                self.emit(t);
            }
        }
    }

    /// Alignment needs at least two plain items, no comments and nothing that spans lines.
    fn can_align(&self, rest: &[SyntaxElement]) -> bool {
        let nodes = rest
            .iter()
            .filter(|e| matches!(e, NodeOrToken::Node(_)))
            .count();
        nodes >= 2
            && rest.iter().all(|e| match e {
                NodeOrToken::Node(n) => !n.text().to_string().contains('\n'),
                NodeOrToken::Token(t) => is_punct(t, ","),
            })
    }

    fn aligned_items(&mut self, rest: &[SyntaxElement], set: bool, depth: usize) {
        // The part before the alias (or before `=`), and the rest, per item.
        let mut parts: Vec<Option<(Doc, Doc)>> = Vec::new();
        for e in rest {
            let NodeOrToken::Node(item) = e else {
                parts.push(None);
                continue;
            };
            let split = children(item)
                .iter()
                .position(|c| match c {
                    NodeOrToken::Node(n) => n.kind() == K::ALIAS && !set,
                    NodeOrToken::Token(t) => set && t.kind() == K::OPERATOR && t.text() == "=",
                })
                .unwrap_or(usize::MAX);
            let elems = children(item);
            let (head, tail) = elems.split_at(split.min(elems.len()));
            let head_doc = self.capture(|b| b.elems(head, depth, None));
            let tail_doc = self.capture(|b| b.elems(tail, depth, None));
            parts.push(Some((head_doc, tail_doc)));
        }
        let width = parts
            .iter()
            .flatten()
            .filter_map(|(h, t)| t.flat_width().filter(|w| *w > 0).and(h.flat_width()))
            .max()
            .unwrap_or(0);
        for (e, part) in rest.iter().zip(parts) {
            match (e, part) {
                (NodeOrToken::Token(t), _) => self.comma(t),
                (_, Some((head, tail))) => {
                    let w = head.flat_width().unwrap_or(0);
                    let has_tail = tail.flat_width() != Some(0);
                    self.flush();
                    self.push(head);
                    if has_tail {
                        self.push(Doc::text(" ".repeat(width.saturating_sub(w) + 1)));
                        self.push(tail);
                    }
                    self.last = None;
                    self.at_line_start = false;
                }
                _ => {}
            }
        }
    }

    fn cond_clause(&mut self, n: &SyntaxNode, depth: usize) {
        let elems = children(n);
        let mut rest = &elems[..];
        if let Some(NodeOrToken::Token(t)) = elems.first() {
            self.emit(t);
            rest = &elems[1..];
        }
        self.open(FrameKind::Group(self.style.where_clause.force()));
        self.open(FrameKind::Indent);
        self.line();
        self.condition(rest, depth);
        self.close();
        self.close();
    }

    /// An expression whose top-level `AND` / `OR` chain breaks with the enclosing group.
    fn condition(&mut self, rest: &[SyntaxElement], depth: usize) {
        for e in rest {
            match e {
                NodeOrToken::Node(c) if bool_op(c).is_some() => self.chain(c),
                NodeOrToken::Node(c) => self.node(c, depth),
                NodeOrToken::Token(t) => self.emit(t),
            }
        }
    }

    fn chain(&mut self, n: &SyntaxNode) {
        let Some(op) = bool_op(n) else { return };
        let mut segs = Vec::new();
        flatten(n, &op, &mut segs);
        for seg in segs {
            match seg {
                Seg::Elem(NodeOrToken::Node(c)) => self.node(&c, 0),
                Seg::Elem(NodeOrToken::Token(t)) => self.emit(&t),
                Seg::Op(t) => match self.style.boolean_operator_position {
                    OperatorPosition::Leading => {
                        self.line();
                        self.emit(&t);
                    }
                    OperatorPosition::Trailing => {
                        self.emit(&t);
                        self.line();
                    }
                },
            }
        }
    }

    fn source_clause(&mut self, n: &SyntaxNode, depth: usize) {
        let elems = children(n);
        if let Some(NodeOrToken::Token(t)) = elems.first() {
            self.emit(t);
        }
        self.open(FrameKind::Group(self.style.join.force()));
        for e in elems.iter().skip(1) {
            match e {
                NodeOrToken::Node(c) => self.source_item(c, depth),
                NodeOrToken::Token(t) if is_punct(t, ",") => {
                    self.emit(t);
                    self.line();
                }
                NodeOrToken::Token(t) => self.emit(t),
            }
        }
        self.close();
    }

    fn source_item(&mut self, n: &SyntaxNode, depth: usize) {
        if n.kind() != K::JOIN_CLAUSE {
            self.node(n, depth);
            return;
        }
        let mut seen_left = false;
        let mut broke = false;
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) if !seen_left => {
                    self.source_item(&c, depth);
                    seen_left = true;
                }
                NodeOrToken::Node(c) if c.kind() == K::JOIN_ON => self.join_on(&c, depth),
                NodeOrToken::Node(c) => self.source_item(&c, depth),
                NodeOrToken::Token(t) => {
                    if seen_left && !broke {
                        self.line();
                        broke = true;
                    }
                    self.emit(&t);
                }
            }
        }
    }

    fn join_on(&mut self, n: &SyntaxNode, depth: usize) {
        let elems = children(n);
        self.open(FrameKind::Group(None));
        let mut rest = &elems[..];
        if let Some(NodeOrToken::Token(t)) = elems.first() {
            self.emit(t);
            rest = &elems[1..];
        }
        self.open(FrameKind::Indent);
        self.condition(rest, depth);
        self.close();
        self.close();
    }

    fn case(&mut self, n: &SyntaxNode, depth: usize) {
        self.open(FrameKind::Group(None));
        let mut indented = false;
        for e in children(n) {
            match e {
                NodeOrToken::Node(c) if matches!(c.kind(), K::WHEN_CLAUSE | K::ELSE_CLAUSE) => {
                    if !indented {
                        self.open(FrameKind::Indent);
                        indented = true;
                    }
                    self.line();
                    self.inline(&c, depth);
                }
                NodeOrToken::Node(c) => self.node(&c, depth),
                NodeOrToken::Token(t) if t.text().eq_ignore_ascii_case("end") => {
                    if indented {
                        self.close();
                        indented = false;
                    }
                    self.line();
                    self.emit(&t);
                }
                NodeOrToken::Token(t) => self.emit(&t),
            }
        }
        if indented {
            self.close();
        }
        self.close();
    }
}
