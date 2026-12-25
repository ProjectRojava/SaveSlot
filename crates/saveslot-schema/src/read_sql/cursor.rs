//! A walk over the significant tokens of one statement: what the DDL reader needs of a parser.

use std::ops::Range;

use saveslot_core::EngineKind;
use saveslot_core::sql::{TokenKind, tokenize_dialect};
use saveslot_lang::sql_dialect;

/// `text[start..end]` of one token.
struct Tok {
    kind: TokenKind,
    range: Range<usize>,
}

pub(super) struct Cursor<'a> {
    text: &'a str,
    toks: Vec<Tok>,
    at: usize,
    /// The engine whose spelling is read: SQLite and the MySQL family keep the case of unquoted
    /// names, the others lower-case them.
    engine: EngineKind,
}

pub(super) type Parsed<T> = Result<T, String>;

impl<'a> Cursor<'a> {
    pub fn new(text: &'a str, engine: EngineKind) -> Self {
        let toks = tokenize_dialect(text, sql_dialect(engine), None)
            .into_iter()
            .filter(|t| {
                !matches!(
                    t.kind,
                    TokenKind::Whitespace
                        | TokenKind::LineComment
                        | TokenKind::BlockComment
                        | TokenKind::Semicolon
                )
            })
            .map(|t| Tok {
                kind: t.kind,
                range: t.range,
            })
            .collect();
        Self {
            text,
            toks,
            at: 0,
            engine,
        }
    }

    fn keep_case(&self) -> bool {
        self.engine == EngineKind::Sqlite || self.engine.is_mysql_family()
    }

    fn slice(&self, range: &Range<usize>) -> &'a str {
        self.text.get(range.clone()).unwrap_or_default()
    }

    fn word_at(&self, i: usize) -> &'a str {
        self.toks.get(i).map_or("", |t| self.slice(&t.range))
    }

    /// Where the next token starts in the text: past the comments before it.
    pub fn start(&self) -> usize {
        self.toks
            .get(self.at)
            .map_or(self.text.len(), |t| t.range.start)
    }

    pub fn done(&self) -> bool {
        self.at >= self.toks.len()
    }

    /// The next token's text.
    pub fn peek(&self) -> &'a str {
        self.word_at(self.at)
    }

    pub fn is(&self, word: &str) -> bool {
        self.peek().eq_ignore_ascii_case(word)
    }

    /// The upper-cased next word, for branching.
    pub fn upper(&self) -> String {
        self.peek().to_ascii_uppercase()
    }

    pub fn advance(&mut self) -> &'a str {
        let word = self.peek();
        self.at += 1;
        word
    }

    /// Consumes `words` (separated by spaces) if they are next.
    pub fn eat(&mut self, words: &str) -> bool {
        let n = words.split(' ').count();
        let found = words
            .split(' ')
            .enumerate()
            .all(|(i, w)| self.word_at(self.at + i).eq_ignore_ascii_case(w));
        if found {
            self.at += n;
        }
        found
    }

    pub fn expect(&mut self, words: &str) -> Parsed<()> {
        if self.eat(words) {
            Ok(())
        } else {
            Err(format!("expected {words} at {:?}", self.peek()))
        }
    }

    /// One name, unquoted as the server would read it.
    pub fn name(&mut self) -> Parsed<String> {
        let Some(tok) = self.toks.get(self.at) else {
            return Err("expected a name at the end".into());
        };
        let text = self.slice(&tok.range);
        let inner = || {
            text.get(1..text.len().saturating_sub(1))
                .unwrap_or_default()
        };
        let name = match tok.kind {
            TokenKind::QuotedIdent if text.starts_with('`') => inner().replace("``", "`"),
            TokenKind::QuotedIdent => inner().replace("\"\"", "\""),
            TokenKind::Word if self.keep_case() => text.to_owned(),
            TokenKind::Word => text.to_ascii_lowercase(),
            // SQLite accepts `'name'` where a name is meant.
            TokenKind::String if self.engine == EngineKind::Sqlite => inner().replace("''", "'"),
            _ if self.engine == EngineKind::Sqlite && text == "[" => {
                self.at += 1;
                let name = self.until_symbol("]");
                self.expect("]")?;
                return Ok(name.to_owned());
            }
            _ => return Err(format!("expected a name at {text:?}")),
        };
        self.at += 1;
        Ok(name)
    }

    /// `name` or `schema.name`.
    pub fn qualified(&mut self) -> Parsed<(Option<String>, String)> {
        let first = self.name()?;
        if !self.eat(".") {
            return Ok((None, first));
        }
        let second = self.name()?;
        // `database.schema.name`: the database says nothing here.
        if self.eat(".") {
            return Ok((Some(second), self.name()?));
        }
        Ok((Some(first), second))
    }

    /// A string literal's value.
    pub fn string(&mut self) -> Parsed<String> {
        let text = self.peek();
        let body = text.strip_prefix(['E', 'e']).unwrap_or(text);
        let Some(inner) = body.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) else {
            return Err(format!("expected a string at {text:?}"));
        };
        self.at += 1;
        if self.engine.is_mysql_family() {
            return Ok(super::mysql::unescape(inner));
        }
        Ok(inner.replace("''", "'"))
    }

    /// The source text from the current token up to (not including) the first token for which
    /// `stop` holds outside parentheses and brackets, or a closing one that was not opened.
    pub fn until(&mut self, stop: impl Fn(&Self) -> bool) -> &'a str {
        let first = self.at;
        let mut depth = 0usize;
        while !self.done() {
            let word = self.peek();
            if depth == 0 && self.at > first && stop(self) {
                break;
            }
            match word {
                "(" | "[" => depth += 1,
                ")" | "]" if depth == 0 => break,
                ")" | "]" => depth -= 1,
                _ => {}
            }
            self.at += 1;
        }
        self.span(first, self.at)
    }

    pub fn until_symbol(&mut self, symbol: &str) -> &'a str {
        let first = self.at;
        while !self.done() && self.peek() != symbol {
            self.at += 1;
        }
        self.span(first, self.at)
    }

    fn span(&self, first: usize, end: usize) -> &'a str {
        if end <= first {
            return "";
        }
        match (self.toks.get(first), self.toks.get(end - 1)) {
            (Some(a), Some(b)) => self.slice(&(a.range.start..b.range.end)),
            _ => "",
        }
    }

    /// Everything that is left.
    pub fn rest(&mut self) -> &'a str {
        let out = self.span(self.at, self.toks.len());
        self.at = self.toks.len();
        out
    }

    /// The text inside the parentheses that open here.
    pub fn parens(&mut self) -> Parsed<&'a str> {
        self.expect("(")?;
        let mut depth = 0usize;
        let first = self.at;
        while !self.done() {
            match self.peek() {
                "(" => depth += 1,
                ")" if depth == 0 => {
                    let inner = self.span(first, self.at);
                    self.at += 1;
                    return Ok(inner);
                }
                ")" => depth -= 1,
                _ => {}
            }
            self.at += 1;
        }
        Err("a parenthesis is not closed".into())
    }

    /// The comma-separated items inside the parentheses that open here.
    pub fn list(&mut self) -> Parsed<Vec<&'a str>> {
        let inner = self.parens()?;
        Ok(split_list(inner, self.engine))
    }

    /// The names inside the parentheses that open here.
    pub fn names(&mut self) -> Parsed<Vec<String>> {
        self.list()?
            .into_iter()
            .map(|item| Cursor::new(item, self.engine).name())
            .collect()
    }
}

/// `text` split at the commas outside parentheses.
pub(super) fn split_list(text: &str, engine: EngineKind) -> Vec<&str> {
    let mut c = Cursor::new(text, engine);
    let mut out = Vec::new();
    while !c.done() {
        out.push(c.until(|c| c.peek() == ","));
        if !c.eat(",") {
            break;
        }
    }
    out
}
