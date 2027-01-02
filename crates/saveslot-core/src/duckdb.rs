//! What can be known about DuckDB without running it (ADR-109): its SQL shape, how a text divides
//! into statements, and what its errors mean. Pure: the driver is `saveslot-duckdb`.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

use crate::dialect::Dialect;
use crate::engine::EngineKind;
use crate::error::DbError;
use crate::page::Dir;

/// What to say when another program holds `file`, from DuckDB's `message`: who it is, and that
/// reading would work when DuckDB says so. `None` when the refusal is about something else, which
/// DuckDB's own words tell better.
pub fn lock_refusal(file: &Path, message: &str) -> Option<String> {
    // macOS and Linux say the first, Windows the second, with each program on a line of its own.
    let holder = ["Conflicting lock is held in ", "File is already open in "]
        .iter()
        .find_map(|said| message.split_once(said).map(|(_, rest)| rest))?;
    let holder = holder.trim_start().lines().next().unwrap_or_default();
    let pid_of = |text: &str| {
        let digits = text.split(|c: char| !c.is_ascii_digit()).next();
        digits.filter(|d| !d.is_empty()).map(str::to_owned)
    };
    let who = match holder.split_once(" (PID ") {
        Some((program, rest)) => pid_of(rest).map(|pid| format!(" ({program}, process {pid})")),
        None => holder
            .strip_prefix("PID ")
            .and_then(pid_of)
            .map(|pid| format!(" (process {pid})")),
    }
    .unwrap_or_default();
    let advice = if message.contains("open this database in read-only mode") {
        "Close it there, or open the file read-only."
    } else {
        "Close it there."
    };
    let file = file.display();
    Some(format!("{file} is open in another program{who}. {advice}"))
}

/// DuckDB's error as SaveSlot's, from the JSON it writes with `errors_as_json`, or from its plain
/// text. `sql` is the statement the user wrote and `prefix_bytes` what SaveSlot put before it in
/// what DuckDB ran: DuckDB's position is a byte offset into that.
pub fn db_error(message: &str, sql: &str, prefix_bytes: usize) -> DbError {
    // A statement that fails to prepare says its kind before the JSON: `Binder Error: {…}`.
    let object = message
        .find('{')
        .filter(|&at| at == 0 || message[..at].ends_with("Error: "))
        .and_then(|at| message.get(at..));
    let json: Option<serde_json::Value> = object.and_then(|text| serde_json::from_str(text).ok());
    let field = |name: &str| json.as_ref()?.get(name)?.as_str();
    let kind = field("exception_type");
    let said = field("exception_message").unwrap_or(message);
    let position = field("position")
        .and_then(|offset| offset.parse::<usize>().ok())
        .and_then(|offset| offset.checked_sub(prefix_bytes))
        .and_then(|offset| sql.get(..offset))
        .and_then(|before| u32::try_from(before.chars().count() + 1).ok());
    DbError {
        sqlstate: sqlstate(
            kind.unwrap_or_default(),
            field("error_subtype").unwrap_or_default(),
            field("type").unwrap_or_default(),
            said,
        )
        .into(),
        severity: "ERROR".into(),
        message: said.into(),
        detail: kind.map(|kind| format!("DuckDB {kind} error")),
        hint: None,
        position,
        context: None,
    }
}

/// DuckDB has no codes of its own, so PostgreSQL's are read from its error types and, where the
/// type says too little, from its wording.
fn sqlstate(kind: &str, subtype: &str, object: &str, said: &str) -> &'static str {
    match kind.to_ascii_lowercase().as_str() {
        "interrupt" => "57014",
        "permission" => "42501",
        "parser" => "42601",
        "conversion" => "22P02",
        "io" => "58030",
        "constraint" if said.starts_with("Violates foreign key") => "23503",
        "constraint" if said.starts_with("NOT NULL constraint") => "23502",
        "constraint" if said.starts_with("CHECK constraint") => "23514",
        "constraint" => "23505",
        // A commit that fails says why only in its text, which can quote a key.
        "transactioncontext" if said.contains("constraint violation") => "23505",
        "transactioncontext" if said.contains("transaction is aborted") => "25P02",
        _ if said.contains("in read-only mode") => "25006",
        "transactioncontext" if said.to_ascii_lowercase().contains("conflict") => "40001",
        "catalog" => match subtype {
            "ENTRY_ALREADY_EXISTS" => "42P07",
            "MISSING_ENTRY" if object == "Table" => "42P01",
            "MISSING_ENTRY" => "42704",
            // A table in a schema that is not there.
            _ if said.starts_with("Table with name") && said.contains("does not exist") => "42P01",
            _ => "XX000",
        },
        "binder"
            if subtype == "COLUMN_NOT_FOUND" || said.contains("does not have a column named") =>
        {
            "42703"
        }
        _ => "XX000",
    }
}

/// One statement of a script, divided as DuckDB's own tokenizer divides it (ADR-109). The engine
/// relies on this: DuckDB runs every statement of a text it is given, so text with two must never
/// be taken for one.
#[derive(Debug)]
pub struct Statement {
    /// Its bytes in the script, from its first token to its last.
    pub range: Range<usize>,
    /// Its first tokens: a bare word in upper case, `None` for anything else.
    words: Vec<Option<String>>,
    tokens: usize,
    imports: bool,
    /// Where its quoted tokens stand: strings and quoted names.
    quotes: Vec<Range<usize>>,
    /// What says what it does: its first word or `(`, and for a `WITH` the one after the named
    /// queries.
    verb: String,
    /// Whether it has a `RETURNING` of its own.
    returning: bool,
    /// Whether a named query of a `WITH` changes data.
    changes_inside: bool,
}

/// What a statement gives back, which says how it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Rows from reading, whose columns can be asked for as text.
    Query,
    /// `INSERT`, `UPDATE`, `DELETE` or `MERGE`.
    Change { returning: bool },
    /// Rows that cannot be asked for as text: `EXPLAIN`, `CALL`, `PRAGMA`, `EXECUTE` and a `WITH`
    /// that changes data on the way.
    Rows,
    /// Nothing to show.
    Command,
}

const CHANGES: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE"];
const READS: &[&str] = &[
    "SELECT",
    "FROM",
    "VALUES",
    "TABLE",
    "DESCRIBE",
    "DESC",
    "SUMMARIZE",
    "SHOW",
    "PIVOT",
    "PIVOT_WIDER",
    "UNPIVOT",
    "PIVOT_LONGER",
    "(",
];

/// What a statement does to the transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Starts one, saying nothing about writing, or `READ ONLY`.
    Begin,
    /// Starts one that says `READ WRITE`.
    BeginWriting,
    /// `COMMIT` or `ROLLBACK`, in any of their spellings.
    End,
}

/// As many tokens as the longest form looked for has.
const KEPT: usize = 6;

impl Statement {
    /// What says what it does: its first word, and for a `WITH` the one after the named queries.
    pub fn verb(&self) -> &str {
        &self.verb
    }

    pub fn shape(&self) -> Shape {
        let verb = self.verb.as_str();
        if self.word(0) == "WITH" && self.changes_inside {
            Shape::Rows
        } else if CHANGES.contains(&verb) {
            Shape::Change {
                returning: self.returning,
            }
        } else if READS.contains(&verb) || verb == "WITH" {
            Shape::Query
        } else if matches!(verb, "EXPLAIN" | "CALL" | "PRAGMA" | "EXECUTE") {
            Shape::Rows
        } else {
            Shape::Command
        }
    }

    fn word(&self, at: usize) -> &str {
        self.words
            .get(at)
            .and_then(Option::as_deref)
            .unwrap_or_default()
    }

    /// Whether it asks DuckDB to fetch or load an extension, or to name a place to fetch from.
    pub fn loads_code(&self) -> bool {
        match (self.word(0), self.word(1)) {
            ("INSTALL" | "LOAD", _) | ("FORCE", "INSTALL") | ("DROP", "EXTENSION") => true,
            ("CREATE", "EXTENSION") => true,
            ("CREATE", "OR") => self.word(3) == "EXTENSION",
            // `UPDATE extensions SET …` is an update of a table.
            ("UPDATE", "EXTENSIONS") => self.tokens == 2 || self.words.get(2) == Some(&None),
            _ => false,
        }
    }

    /// `Some` only for the exact forms of DuckDB's grammar.
    pub fn control(&self) -> Option<Control> {
        if self.tokens > self.words.len() {
            return None;
        }
        let rest: Vec<&str> = (1..self.tokens).map(|at| self.word(at)).collect();
        let rest = match rest.first() {
            Some(&("WORK" | "TRANSACTION")) => &rest[1..],
            _ => &rest[..],
        };
        match (self.word(0), rest) {
            ("BEGIN" | "START", [] | ["READ", "ONLY"]) => Some(Control::Begin),
            ("BEGIN" | "START", ["READ", "WRITE"]) => Some(Control::BeginWriting),
            ("COMMIT" | "END" | "ROLLBACK" | "ABORT", []) => Some(Control::End),
            _ => None,
        }
    }

    /// Whether it is an `ATTACH`, which DuckDB itself keeps from opening a file twice.
    pub fn attaches(&self) -> bool {
        self.word(0) == "ATTACH"
    }

    /// What its strings and quoted names say, read from the `sql` it was found in. A file is named
    /// in either.
    pub fn quoted(&self, sql: &str) -> Vec<String> {
        self.quotes
            .iter()
            .filter_map(|range| sql.get(range.clone()))
            .map(unquoted)
            .collect()
    }

    /// Whether DuckDB would run statements read from files: `IMPORT DATABASE`, also as a pragma. A
    /// pragma whose name is quoted counts, since the name is not read here.
    pub fn runs_a_script_from_disk(&self) -> bool {
        self.imports || (self.word(0) == "PRAGMA" && self.words.get(1) == Some(&None))
    }
}

/// The statements of `sql`. Empty ones are left out, as DuckDB leaves them out. Text DuckDB would
/// refuse to parse is divided somehow: none of it runs.
pub fn statements(sql: &str) -> Vec<Statement> {
    let text = without_unicode_spaces(sql);
    let b = text.as_ref();
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let mut all = Vec::new();
    let mut open: Option<Statement> = None;
    let mut last_word_was_import = false;
    // How deep in brackets, and the token before, in upper case.
    let mut depth = 0usize;
    let mut before = String::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let c = b[i];
        let mut word = false;
        let mut quote = false;
        match c {
            b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' => {
                i += 1;
                continue;
            }
            b'-' if at(i + 1) == b'-' => {
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                    i += 1;
                }
                continue;
            }
            b'/' if at(i + 1) == b'*' => {
                i = after_comment(b, i);
                continue;
            }
            b';' => {
                all.extend(open.take());
                i += 1;
                continue;
            }
            b'\'' => {
                i = after_string(b, i + 1, false);
                quote = true;
            }
            b'"' | b'`' => {
                i = after_quoted(b, i + 1, c);
                quote = true;
            }
            b'$' => {
                i = after_dollar(b, i);
                quote = i > start + 1;
            }
            b'0'..=b'9' => i = after_number(b, i),
            b'.' if at(i + 1).is_ascii_digit() => i = after_number(b, i),
            b'N' | b'n' | b'X' | b'x' | b'E' | b'e' | b'B' | b'b' if at(i + 1) == b'\'' => {
                i = after_string(b, i + 2, matches!(c, b'E' | b'e'));
                quote = true;
            }
            c if starts_or_carries_a_word(c) => {
                i += 1;
                while i < b.len() && (b[i] == b'$' || starts_or_carries_a_word(b[i])) {
                    i += 1;
                }
                word = true;
            }
            _ => i += 1,
        }
        let end = i.min(b.len());
        let word = word.then(|| String::from_utf8_lossy(&b[start..end]).to_ascii_uppercase());
        let statement = open.get_or_insert_with(|| {
            last_word_was_import = false;
            depth = 0;
            before.clear();
            Statement {
                range: start..end,
                words: Vec::new(),
                tokens: 0,
                imports: false,
                quotes: Vec::new(),
                verb: String::new(),
                returning: false,
                changes_inside: false,
            }
        });
        statement.range.end = end;
        statement.tokens += 1;
        if quote {
            statement.quotes.push(start..end);
        }
        statement.imports |= match word.as_deref() {
            Some("IMPORT_DATABASE") => true,
            Some("DATABASE") => last_word_was_import,
            _ => false,
        };
        last_word_was_import = word.as_deref() == Some("IMPORT");
        if statement.words.len() < KEPT {
            statement.words.push(word.clone());
        }
        let token = match (&word, c) {
            (Some(word), _) => word.as_str(),
            (None, b'(') => "(",
            (None, b')') => ")",
            (None, b',') => ",",
            _ => "",
        };
        if statement.tokens == 1 {
            statement.verb = token.to_owned();
        } else if statement.verb == "WITH" && depth == 0 {
            // A named query may be called like a verb; the statement's own follows none of these.
            let names = matches!(before.as_str(), "WITH" | "RECURSIVE" | ",");
            let verb = CHANGES.contains(&token) || READS.contains(&token);
            if verb && !names && (token != "(" || before == ")") {
                statement.verb = token.to_owned();
            }
        }
        statement.changes_inside |= before == "(" && CHANGES.contains(&token);
        statement.returning |= depth == 0 && token == "RETURNING";
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        before.clear();
        before.push_str(token);
    }
    all.extend(open);
    all
}

/// The text of a quoted token, its quotes and escapes taken off.
fn unquoted(token: &str) -> String {
    let inside = |open: usize, close: usize| {
        token
            .get(open..token.len().saturating_sub(close))
            .unwrap_or_default()
    };
    match token.as_bytes() {
        [quote @ (b'\'' | b'"' | b'`'), ..] => {
            let quote = char::from(*quote);
            inside(1, 1).replace(&format!("{quote}{quote}"), &quote.to_string())
        }
        [b'E' | b'e', b'\'', ..] => {
            let mut said = String::new();
            let mut rest = inside(2, 1).chars().peekable();
            while let Some(c) = rest.next() {
                match c {
                    // Enough for a path: a backslash stands for what follows it.
                    '\\' => said.extend(rest.next()),
                    '\'' => {
                        rest.next_if_eq(&'\'');
                        said.push('\'');
                    }
                    other => said.push(other),
                }
            }
            said
        }
        [b'$', ..] => {
            let mark = token.get(1..).and_then(|rest| rest.find('$')).unwrap_or(0) + 2;
            inside(mark, mark).to_owned()
        }
        _ => inside(2, 1).replace("''", "'"),
    }
}

/// DuckDB's `CharacterIsKeyword`: not space, punctuation, an operator or a quote.
fn starts_or_carries_a_word(c: u8) -> bool {
    !matches!(c, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
        && !b"(){}[],:?$#+-*/%^<>=~!@&|';\".".contains(&c)
}

/// Past a `/* … */` comment, which may hold further ones.
fn after_comment(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < b.len() {
        match (b[i], b.get(i + 1)) {
            (b'/', Some(b'*')) => {
                depth += 1;
                i += 2;
            }
            (b'*', Some(b'/')) => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    i
}

/// Past a string whose text starts at `i`.
fn after_string(b: &[u8], mut i: usize, backslashes: bool) -> usize {
    while i < b.len() {
        match b[i] {
            b'\\' if backslashes => i += 2,
            b'\'' if b.get(i + 1) == Some(&b'\'') => i += 2,
            b'\'' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// Past a quoted name whose text starts at `i`.
fn after_quoted(b: &[u8], mut i: usize, quote: u8) -> usize {
    while i < b.len() {
        if b[i] != quote {
            i += 1;
        } else if b.get(i + 1) == Some(&quote) {
            i += 2;
        } else {
            return i + 1;
        }
    }
    b.len()
}

/// Past what a `$` starts: a `$tag$ … $tag$` string, or else the `$` alone (`$1`, `$name`).
fn after_dollar(b: &[u8], i: usize) -> usize {
    if b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        return i + 1;
    }
    let tag = b[i + 1..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_' || **c >= 0x80)
        .count();
    let close = i + 1 + tag;
    if b.get(close) != Some(&b'$') {
        return i + 1;
    }
    let marker = &b[i..=close];
    b[close + 1..]
        .windows(marker.len())
        .position(|w| w == marker)
        .map_or(b.len(), |found| close + 1 + found + marker.len())
}

/// Past a number. It gives back a trailing `e`, sign or `_`, which then starts what follows.
fn after_number(b: &[u8], start: usize) -> usize {
    let scientific = |c: u8| matches!(c, b'e' | b'E');
    let mut i = start + 1;
    while i < b.len() {
        let (c, previous) = (b[i], b[i - 1]);
        let carries_on = c.is_ascii_digit()
            || c == b'.'
            || (c == b'_'
                && previous.is_ascii_digit()
                && b.get(i + 1).is_some_and(u8::is_ascii_digit))
            || (scientific(c)
                && !scientific(previous)
                && (b[start].is_ascii_digit() || previous.is_ascii_digit()))
            || (matches!(c, b'+' | b'-') && scientific(previous));
        if !carries_on {
            while !(b[i - 1].is_ascii_digit() || b[i - 1] == b'.') {
                i -= 1;
            }
            break;
        }
        i += 1;
    }
    i
}

/// DuckDB turns these into plain spaces before it reads a statement, outside what it takes for a
/// quoted part by rules of its own (`Parser::StripUnicodeSpaces`, ported as it is). Each byte
/// becomes a space, so that positions stay the same.
fn without_unicode_spaces(sql: &str) -> Cow<'_, [u8]> {
    let q = sql.as_bytes();
    if sql.is_ascii() {
        return Cow::Borrowed(q);
    }
    let n = q.len();
    let tag_start = |c: u8| c.is_ascii_alphabetic() || c == b'_' || c >= 0x80;
    let mut spaces: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    'regular: while i + 2 < n {
        let width = match (q[i], q[i + 1], q[i + 2]) {
            (0xC2, 0xA0, _) => 2,
            (0xE2, 0x80, 0x80..=0x8B | 0xAF) => 3,
            (0xE2, 0x81, 0x9F | 0xA0) => 3,
            (0xE3, 0x80, 0x80) | (0xEF, 0xBB, 0xBF) => 3,
            _ => 0,
        };
        if width > 0 {
            spaces.push(i..i + width);
        } else if q[i] == b'"' || q[i] == b'\'' {
            let quote = q[i];
            i += 1;
            while i + 1 < n {
                if q[i] == quote {
                    if q[i + 1] == quote {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue 'regular;
                }
                i += 1;
            }
            break;
        } else if q[i] == b'$' && (q[i + 1] == b'$' || tag_start(q[i + 1])) {
            i += 1;
            let start = i;
            while i + 2 < n && q[i] != b'$' {
                if !(tag_start(q[i]) || q[i].is_ascii_digit()) {
                    continue 'regular;
                }
                i += 1;
            }
            if i + 2 >= n {
                break;
            }
            let tag = &q[start..i];
            while i + 2 < n {
                if q[i] == b'$'
                    && n - (i + 1) > tag.len()
                    && q[i + tag.len() + 1] == b'$'
                    && q[i + 1..i + 1 + tag.len()] == *tag
                {
                    i += tag.len() + 1;
                    continue 'regular;
                }
                i += 1;
            }
            break;
        } else if q[i] == b'-' && q[i + 1] == b'-' {
            while i < n {
                if q[i] == b'\n' || q[i] == b'\r' {
                    continue 'regular;
                }
                i += 1;
            }
            break;
        }
        i += 1;
    }
    if spaces.is_empty() {
        return Cow::Borrowed(q);
    }
    let mut out = q.to_vec();
    for space in spaces {
        out[space].fill(b' ');
    }
    Cow::Owned(out)
}

#[derive(Debug)]
pub struct DuckDbDialect;

const TYPES: &[&str] = &[
    "bigint",
    "bit",
    "blob",
    "boolean",
    "date",
    "decimal",
    "double",
    "float",
    "hugeint",
    "integer",
    "interval",
    "json",
    "smallint",
    "time",
    "timestamp",
    "timestamp with time zone",
    "tinyint",
    "ubigint",
    "uinteger",
    "usmallint",
    "utinyint",
    "uuid",
    "varchar",
];

/// A bare `BLOB`, whose text is `\x` hex as on the other engines. Inside a list or struct it keeps
/// DuckDB's own text, which reads back as well.
/// The type of a number column SaveSlot creates: a bare `numeric` is DECIMAL(18,3) in DuckDB.
pub const NEW_NUMBER_TYPE: &str = "DECIMAL(38,10)";

/// Whether [`NEW_NUMBER_TYPE`] would round the number `text`: it has more than ten decimals.
/// `false` for text that is not a number, which DuckDB refuses by itself.
pub fn rounds_new_number(text: &str) -> bool {
    let t = text.trim().trim_start_matches(['-', '+']);
    let (mantissa, exponent) = match t.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i64>().unwrap_or(0)),
        None => (t, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    if !digits(whole) || !digits(fraction) {
        return false;
    }
    // Where the last digit that is not zero stands, counted right of the point.
    let all: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes())
        .filter(|b| *b != b'_')
        .collect();
    let Some(last) = all.iter().rposition(|b| *b != b'0') else {
        return false;
    };
    let point = i64::try_from(whole.bytes().filter(|b| *b != b'_').count()).unwrap_or(i64::MAX);
    let last = i64::try_from(last).unwrap_or(i64::MAX);
    (last - point + 1).saturating_sub(exponent) > 10
}

/// DuckDB's names for its one binary type. A load or a copy may use any of them.
fn is_blob(type_name: &str) -> bool {
    ["blob", "bytea", "binary", "varbinary"]
        .iter()
        .any(|name| type_name.trim().eq_ignore_ascii_case(name))
}

/// The value of the text `expr` in a column of `type_name`: what an edit and a load write. DuckDB
/// casts the text itself, except that `\x` hex is a blob's bytes, as SaveSlot shows them.
pub fn cast_text(expr: &str, type_name: &str) -> String {
    if is_blob(type_name) {
        format!(
            "CASE WHEN starts_with({expr}::VARCHAR, '\\x') THEN unhex(substr({expr}::VARCHAR, 3)) \
             ELSE encode({expr}::VARCHAR) END"
        )
    } else {
        format!("{expr}::VARCHAR::{type_name}")
    }
}

/// Whether a type, as DuckDB spells it, is or contains a `UNION` or `VARIANT`. Quoted parts are
/// field names and enum labels. An unquoted field may be called `variant`, but then its type
/// follows.
fn keeps_no_type(type_name: &str) -> bool {
    let mut plain = String::with_capacity(type_name.len());
    let mut quote = None;
    for c in type_name.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                plain.push(' ');
            }
            None => plain.push(c.to_ascii_uppercase()),
        }
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut rest = plain.as_str();
    while let Some(start) = rest.find(is_word) {
        let word_on = &rest[start..];
        let (word, after) =
            word_on.split_at(word_on.find(|c| !is_word(c)).unwrap_or(word_on.len()));
        let next = after.trim_start().chars().next();
        match word {
            "UNION" if next == Some('(') => return true,
            "VARIANT" if matches!(next, None | Some(')' | ',' | '[')) => return true,
            _ => rest = after,
        }
    }
    false
}

/// The labels of an `ENUM('a', 'b')` type, as DuckDB writes it; empty for any other type.
pub fn enum_labels(type_name: &str) -> Vec<String> {
    let Some(body) = type_name
        .strip_prefix("ENUM(")
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return Vec::new();
    };
    let mut labels = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\'' {
            continue;
        }
        let mut label = String::new();
        // A quote is written twice; every other character stands for itself.
        while let Some(c) = chars.next() {
            if c == '\'' && chars.next_if_eq(&'\'').is_none() {
                break;
            }
            label.push(c);
        }
        labels.push(label);
    }
    labels
}

impl Dialect for DuckDbDialect {
    fn engine(&self) -> EngineKind {
        EngineKind::DuckDb
    }
    fn text_expr(&self, expr: &str) -> String {
        format!("{expr}::VARCHAR")
    }
    fn typed_param(&self, n: usize, type_name: &str) -> String {
        cast_text(&format!("${n}"), type_name)
    }
    fn text_param(&self, n: usize) -> String {
        format!("${n}::VARCHAR")
    }
    fn select_expr(&self, quoted_column: &str, type_name: &str) -> String {
        if is_blob(type_name) {
            format!("'\\x' || lower(hex({quoted_column}))")
        } else {
            self.text_expr(quoted_column)
        }
    }
    fn exact_text_expr(&self, quoted_column: &str, type_name: &str) -> String {
        self.select_expr(quoted_column, type_name)
    }
    /// Backslashes are not special in DuckDB strings.
    fn literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }
    fn default_schema(&self) -> &'static str {
        "main"
    }
    /// As a string: DuckDB splits an identifier here again and stumbles over its quotes, and `USE`
    /// would prefer a database of that name.
    fn choose_schema_sql(&self, schema: &str) -> Option<String> {
        let quoted = self.quote_ident(schema).ok()?;
        Some(format!("SET search_path = {}", self.literal(&quoted)))
    }
    fn set_setting_sql(&self, name: &str, value: &str) -> String {
        format!("SET GLOBAL {name} = {}", self.literal(value))
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        TYPES
    }
    /// The driver enforces it (ADR-109 §4).
    fn read_only_session_sql(&self) -> Option<&'static str> {
        None
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        Some(if analyze {
            format!("EXPLAIN (ANALYZE, FORMAT json) {stmt}")
        } else {
            format!("EXPLAIN (FORMAT json) {stmt}")
        })
    }
    fn nulls_first_when_ascending(&self) -> bool {
        false
    }
    /// DuckDB puts NULLs last in both directions, but a page read backwards must be the exact
    /// reverse of one read forwards.
    fn order_nulls(&self, dir: Dir) -> &'static str {
        match dir {
            Dir::Asc => " NULLS LAST",
            Dir::Desc => " NULLS FIRST",
        }
    }
    /// Lists, arrays, structs and maps are typed as DuckDB writes them, which is easy to get
    /// wrong: the check is the very cast that applies the value.
    fn cast_check_sql(&self, type_name: &str) -> Option<String> {
        let nested = type_name.ends_with(']')
            || type_name.starts_with("STRUCT(")
            || type_name.starts_with("MAP(");
        nested.then(|| format!("SELECT {}", self.typed_param(1, type_name)))
    }
    fn read_only_type(&self, type_name: &str) -> Option<&'static str> {
        keeps_no_type(type_name).then_some("DuckDB's text for it does not keep each value's type")
    }
    /// `UPDATE … RETURNING` fails with a false foreign key error on a table that another refers to
    /// (ADR-109 §11), so the driver counts.
    fn counts_rows_by_returning(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use crate::duckdb::lock_refusal;
    use crate::{
        Capabilities, ConnectionProfile, Dialect, Dir, DuckDbOpenMode, DuckDbSettings, EngineKind,
        SqliteSettings, dialect_for,
    };
    use std::path::Path;

    fn duck() -> &'static dyn Dialect {
        dialect_for(EngineKind::DuckDb)
    }

    #[test]
    fn duckdb_offers_what_an_embedded_engine_without_savepoints_can() {
        use Capabilities as C;
        assert_eq!(
            EngineKind::DuckDb.capabilities(),
            C::LOCAL_FILE
                | C::IN_MEMORY
                | C::TRANSACTIONS
                | C::MULTIPLE_DATABASES
                | C::SCHEMAS
                | C::SERVER_CANCEL
                | C::STATEMENT_TIMEOUT
                | C::COMMENTS
                | C::RETURNING
                | C::UPDATE_DEFAULT
                | C::TRANSACTIONAL_DDL
                | C::RUNS_STATEMENTS
        );
    }

    #[test]
    fn only_sqlite_backs_up_its_file_and_goes_on_after_a_refused_row() {
        for e in EngineKind::ALL {
            for only in [
                Capabilities::FILE_BACKUP,
                Capabilities::ROW_ERRORS_KEEP_TRANSACTION,
            ] {
                assert_eq!(
                    e.capabilities().contains(only),
                    e == EngineKind::Sqlite,
                    "{e:?}"
                );
            }
        }
    }

    #[test]
    fn duckdb_values_travel_as_text() {
        let d = duck();
        assert_eq!(d.typed_param(2, "INTEGER[]"), "$2::VARCHAR::INTEGER[]");
        // Without `\x` it is text and stays as typed, not cut short and read as hex.
        assert_eq!(
            d.typed_param(1, "BLOB"),
            "CASE WHEN starts_with($1::VARCHAR, '\\x') THEN unhex(substr($1::VARCHAR, 3)) \
             ELSE encode($1::VARCHAR) END"
        );
        assert_eq!(d.typed_param(1, "BLOB[]"), "$1::VARCHAR::BLOB[]");
        assert_eq!(d.text_param(1), "$1::VARCHAR");
        let hex = "'\\x' || lower(hex(\"b\"))";
        assert_eq!(d.select_expr("\"b\"", "BLOB"), hex);
        assert_eq!(d.select_expr("\"b\"", "blob"), hex);
        assert_eq!(d.exact_text_expr("\"b\"", "BLOB"), hex);
        assert_eq!(d.select_expr("\"n\"", "HUGEINT"), "\"n\"::VARCHAR");
        assert_eq!(d.literal("a\\b'c"), "'a\\b''c'");
        assert_eq!(d.default_schema(), "main");
        assert_eq!(
            d.choose_schema_sql("my \"x'").as_deref(),
            Some("SET search_path = '\"my \"\"x\'\'\"'")
        );
        assert!(!d.counts_rows_by_returning() && d.insert_returning());
        assert!(d.read_only_session_sql().is_none());
        assert_eq!(
            (d.order_nulls(Dir::Asc), d.order_nulls(Dir::Desc)),
            (" NULLS LAST", " NULLS FIRST")
        );
        assert!(!d.nulls_first_when_ascending());
        assert_eq!(
            d.explain_sql("SELECT 1", true).as_deref(),
            Some("EXPLAIN (ANALYZE, FORMAT json) SELECT 1")
        );
    }

    #[test]
    fn the_other_engines_leave_the_order_of_nulls_to_the_server() {
        for e in EngineKind::ALL
            .into_iter()
            .filter(|e| *e != EngineKind::DuckDb)
        {
            let d = dialect_for(e);
            assert_eq!(
                (d.order_nulls(Dir::Asc), d.order_nulls(Dir::Desc)),
                ("", "")
            );
            assert_eq!(d.read_only_type("UNION(n INTEGER)"), None);
        }
    }

    #[test]
    fn a_nested_duckdb_value_is_checked_with_the_cast_that_applies_it() {
        let d = duck();
        for t in [
            "INTEGER[]",
            "VARCHAR[3]",
            "STRUCT(a INTEGER)",
            "STRUCT(a INTEGER)[]",
            "MAP(VARCHAR, INTEGER)",
        ] {
            assert_eq!(
                d.cast_check_sql(t),
                Some(format!("SELECT $1::VARCHAR::{t}")),
                "{t}"
            );
        }
        for t in ["INTEGER", "VARCHAR", "DECIMAL(4,1)", "ENUM('[a]')", "BLOB"] {
            assert_eq!(d.cast_check_sql(t), None, "{t}");
        }
        assert_eq!(
            dialect_for(EngineKind::Postgres).cast_check_sql("integer[]"),
            None
        );
    }

    #[test]
    fn a_duckdb_union_or_variant_column_is_read_only_at_any_depth() {
        let d = duck();
        for t in [
            "UNION(n INTEGER, s VARCHAR)",
            "UNION(n INTEGER)[]",
            "STRUCT(a VARIANT)",
            "MAP(VARCHAR, union(a integer))",
            "VARIANT",
        ] {
            assert_eq!(
                d.read_only_type(t),
                Some("DuckDB's text for it does not keep each value's type"),
                "{t}"
            );
        }
        // Names inside a type are not types, and neither are enum labels.
        for t in [
            "STRUCT(\"UNION\" INTEGER)",
            "STRUCT(\"a\"\" VARIANT\" INTEGER)",
            "ENUM('UNION', 'it''s a VARIANT')",
            "STRUCT(reunion INTEGER, variant_id BIGINT)",
            "VARCHAR",
        ] {
            assert_eq!(d.read_only_type(t), None, "{t}");
        }
    }

    #[test]
    fn blobs_are_copied_as_the_bytes_they_show() {
        use crate::display::TypeClass;
        use crate::extract::sql_literal;
        let lit = |v| sql_literal(duck(), TypeClass::Bytea, Some(v));
        assert_eq!(lit("\\x00ff"), "unhex('00ff')");
        assert_eq!(lit("plain"), "'plain'");
    }

    #[test]
    fn only_numbers_with_more_than_ten_decimals_would_be_rounded() {
        for kept in [
            "0",
            "-12.5",
            "1.0000000000",
            "1.50000000000000",
            "0.0123456789",
            "1e-10",
            "0.000000000001e3",
            "100",
            "0.0000000000000",
            "abc",
            "",
            "nan",
        ] {
            assert!(!super::rounds_new_number(kept), "{kept}");
        }
        for rounded in [
            "0.12345678901",
            "-1.00000000001",
            "1e-11",
            " +.00000000001 ",
        ] {
            assert!(super::rounds_new_number(rounded), "{rounded}");
        }
    }

    #[test]
    fn duckdb_types_are_never_called_exact_on_another_engine() {
        use crate::type_map::{Fidelity, map_type};
        let map = |from, to, t| {
            let m = map_type(from, to, t);
            (m.name, m.fidelity)
        };
        let (pg, dk) = (EngineKind::Postgres, EngineKind::DuckDb);
        assert_eq!(
            map(pg, dk, "integer"),
            ("integer".into(), Fidelity::Approximate)
        );
        assert_eq!(
            map(dk, pg, "BIGINT"),
            ("bigint".into(), Fidelity::Approximate)
        );
        assert_eq!(map(dk, dk, "HUGEINT"), ("HUGEINT".into(), Fidelity::Exact));
    }

    #[test]
    fn what_a_later_plan_brings_is_refused_or_not_offered() {
        use crate::maintenance::{Target, offered};
        let database = Target::Database("sales".into());
        assert!(offered(EngineKind::DuckDb, &database).is_empty());
        let on = crate::plan::ExplainOn {
            engine: EngineKind::DuckDb,
            caps: EngineKind::DuckDb.capabilities(),
            server_version: "2.0.1",
            in_transaction: false,
            read_only: false,
            transactional: true,
        };
        let class = crate::GuardClass::Read;
        let refused = crate::plan::explain_request("SELECT 1", class, false, &on).unwrap_err();
        assert_eq!(refused.0, "Explain is not available for DuckDB yet.");
    }

    #[test]
    fn no_database_of_the_user_is_taken_for_a_system_one() {
        use crate::schema::is_system_database;
        assert!(is_system_database(EngineKind::DuckDb, "system"));
        assert!(is_system_database(EngineKind::DuckDb, "temp"));
        assert!(!is_system_database(EngineKind::DuckDb, "templates"));
    }

    #[test]
    fn a_file_held_elsewhere_is_said_in_saveslots_words() {
        let said = |message: &str| lock_refusal(Path::new("/a.duckdb"), message);
        // macOS and Linux.
        let unix = "IO Error: Could not set lock on file \"/a.duckdb\": Conflicting lock is held in \
                    /Apps/A (beta).app/a (PID 71) by user ana";
        assert_eq!(
            said(&format!("{unix}. See also https://duckdb.org")).as_deref(),
            Some(
                "/a.duckdb is open in another program (/Apps/A (beta).app/a, process 71). \
                 Close it there."
            )
        );
        assert!(
            said(&format!(
                "{unix}. However, you would be able to open this database in read-only mode, e.g."
            ))
            .unwrap()
            .ends_with("Close it there, or open the file read-only.")
        );
        // Windows lists each program on a line of its own.
        let windows = "IO Error: Cannot open file \"/a.duckdb\": in use.\n\
                       File is already open in \nC:\\b.exe (PID 5)\nC:\\c.exe (PID 6)";
        assert_eq!(
            said(windows).as_deref(),
            Some("/a.duckdb is open in another program (C:\\b.exe, process 5). Close it there.")
        );
        // DuckDB does not always learn the program's name.
        let unnamed =
            "IO Error: Could not set lock on file \"x\": Conflicting lock is held in PID 9";
        assert_eq!(
            said(unnamed).as_deref(),
            Some("/a.duckdb is open in another program (process 9). Close it there.")
        );
        assert_eq!(
            said("IO Error: Could not set lock on file \"x\": Conflicting lock is held in ?")
                .as_deref(),
            Some("/a.duckdb is open in another program. Close it there.")
        );
        // Not a lock held by someone: DuckDB's own words say more.
        for other in [
            "IO Error: Could not set lock on file \"x\": File locks are not supported for this file system",
            "IO Error: The file \"x\" exists, but it is not a valid DuckDB database file!",
        ] {
            assert_eq!(said(other), None, "{other}");
        }
    }

    #[test]
    fn a_duckdb_profile_opens_a_file_or_memory() {
        let missing = std::env::temp_dir().join("phase19_nowhere/sales.duckdb");
        let mut p = ConnectionProfile::duckdb("Sales", DuckDbSettings::new(&missing));
        assert_eq!(p.engine, EngineKind::DuckDb);
        assert_eq!(p.file_path(), Some(missing.as_path()));
        assert_eq!(p.database, "sales");
        assert_eq!(p.summary(), missing.display().to_string());
        assert_eq!(
            p.validate().unwrap_err().to_string(),
            format!(
                "invalid input: database file not found: {}",
                missing.display()
            )
        );
        assert_eq!(p.missing_files(), [missing.as_path()]);

        p.duckdb.as_mut().unwrap().open_mode = DuckDbOpenMode::Create;
        p.validate().unwrap();
        p.read_only = true;
        assert!(p.validate().is_err(), "a read-only profile creates nothing");

        let mut p = ConnectionProfile::duckdb("Scratch", DuckDbSettings::in_memory());
        p.validate().unwrap();
        assert_eq!((p.file_path(), p.summary().as_str()), (None, "in memory"));
        assert_eq!(p.database, "memory");
        assert!(p.missing_files().is_empty());
        // Nothing to point elsewhere.
        p.set_file_path("/x".into());
        assert_eq!(p.file_path(), None);
        assert!(p.duckdb.as_ref().unwrap().path.as_os_str().is_empty());
    }

    #[test]
    fn a_read_only_open_mode_makes_a_read_only_profile() {
        let mut settings = DuckDbSettings::new("/a.duckdb");
        settings.open_mode = DuckDbOpenMode::ReadOnly;
        assert!(ConnectionProfile::duckdb("a", settings).read_only);
    }

    #[test]
    fn duckdb_profiles_are_the_same_target_when_they_open_the_same_file() {
        let file = |p: &str| ConnectionProfile::duckdb("x", DuckDbSettings::new(p));
        assert!(file("/a").same_target(&file("/a")));
        assert!(!file("/a").same_target(&file("/b")));
        let sqlite = ConnectionProfile::sqlite("x", SqliteSettings::new("/a"));
        assert!(!file("/a").same_target(&sqlite) && !sqlite.same_target(&file("/a")));
        // Each in-memory database is its own.
        let memory = || ConnectionProfile::duckdb("m", DuckDbSettings::in_memory());
        assert!(!memory().same_target(&memory()));
    }

    #[test]
    fn settings_of_another_engine_in_the_file_are_not_used() {
        let mut p = ConnectionProfile::duckdb("d", DuckDbSettings::new("/d"));
        p.sqlite = Some(SqliteSettings::new("/l"));
        assert_eq!(p.file_path(), Some(Path::new("/d")));
        p.set_file_path("/moved".into());
        assert_eq!(p.duckdb.as_ref().unwrap().path, Path::new("/moved"));
        p.engine = EngineKind::Sqlite;
        assert_eq!(p.file_path(), Some(Path::new("/l")));
        // Without any, nothing is said to be in memory.
        p.sqlite = None;
        assert_ne!(p.summary(), "in memory");
    }

    #[test]
    fn a_duckdb_profile_round_trips_through_toml() {
        for settings in [
            DuckDbSettings::new("/data/sales.duckdb"),
            DuckDbSettings::in_memory(),
        ] {
            let p = ConnectionProfile::duckdb("Sales", settings);
            let text = toml::to_string(&p).unwrap();
            assert!(text.contains("engine = \"duckdb\""), "{text}");
            assert_eq!(toml::from_str::<ConnectionProfile>(&text).unwrap(), p);
        }
        let text = toml::to_string(&DuckDbSettings::in_memory()).unwrap();
        assert_eq!(text, "open_mode = \"memory\"\n");
    }

    #[test]
    fn a_file_path_is_moved_whichever_embedded_engine_it_is() {
        let mut lite = ConnectionProfile::sqlite("l", SqliteSettings::new("/a"));
        let mut duck = ConnectionProfile::duckdb("d", DuckDbSettings::new("/a"));
        for p in [&mut lite, &mut duck] {
            p.set_file_path("/b".into());
            assert_eq!(p.file_path(), Some(Path::new("/b")));
        }
        assert_eq!(ConnectionProfile::new("server").file_path(), None);
    }
}

#[cfg(test)]
mod statement_tests {
    use super::{Control, Shape, statements};

    #[test]
    fn what_a_statement_does_says_how_its_rows_are_read() {
        let change = |returning| Shape::Change { returning };
        for (sql, shape) in [
            ("SELECT 1", Shape::Query),
            (" -- a note\n from t", Shape::Query),
            ("VALUES (1)", Shape::Query),
            ("TABLE t", Shape::Query),
            ("DESCRIBE t", Shape::Query),
            ("desc t", Shape::Query),
            ("SUMMARIZE t", Shape::Query),
            ("SHOW TABLES", Shape::Query),
            ("PIVOT u ON k USING sum(v)", Shape::Query),
            ("UNPIVOT u ON y INTO NAME n VALUE w", Shape::Query),
            ("(SELECT 1) UNION (SELECT 2)", Shape::Query),
            ("WITH q AS (SELECT 1) SELECT * FROM q", Shape::Query),
            (
                "with recursive update(x) as (select 1), delete as not materialized (select 2) from update",
                Shape::Query,
            ),
            (
                "WITH q AS (SELECT 1) (SELECT * FROM q) UNION SELECT 2",
                Shape::Query,
            ),
            ("INSERT INTO t VALUES (1)", change(false)),
            ("insert into t values (1) returning *", change(true)),
            ("UPDATE t SET a = 1 RETURNING a", change(true)),
            ("DELETE FROM t", change(false)),
            (
                "MERGE INTO t USING s ON t.i = s.i WHEN MATCHED THEN DELETE",
                change(false),
            ),
            (
                "WITH q AS (SELECT 1) INSERT INTO t SELECT * FROM q RETURNING i",
                change(true),
            ),
            // Not its own: in a string, a quoted name or a subquery.
            (
                "INSERT INTO t VALUES ('returning', (SELECT 1 AS \"returning\"))",
                change(false),
            ),
            // DuckDB runs a change inside a `WITH` only at the top, so it cannot be wrapped.
            (
                "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
                Shape::Rows,
            ),
            ("EXPLAIN SELECT 1", Shape::Rows),
            ("CALL pragma_version()", Shape::Rows),
            ("PRAGMA version", Shape::Rows),
            ("EXECUTE p", Shape::Rows),
            ("CREATE TABLE t AS SELECT 1", Shape::Command),
            ("SET threads = 2", Shape::Command),
            ("BEGIN", Shape::Command),
            ("COPY t TO 'x.csv'", Shape::Command),
        ] {
            assert_eq!(statements(sql)[0].shape(), shape, "{sql}");
        }
    }

    fn texts(sql: &str) -> Vec<&str> {
        statements(sql)
            .iter()
            .map(|s| &sql[s.range.clone()])
            .collect()
    }

    #[test]
    fn a_script_is_divided_as_duckdb_divides_it() {
        for (sql, expected) in [
            ("", vec![]),
            (" ;; -- nothing\n /* ; */ ;", vec![]),
            ("SELECT 1", vec!["SELECT 1"]),
            ("SELECT 1; -- done", vec!["SELECT 1"]),
            (";SELECT 1;;SELECT 2;", vec!["SELECT 1", "SELECT 2"]),
            (
                "SELECT 'a;b', \"c;d\", `e;f`",
                vec!["SELECT 'a;b', \"c;d\", `e;f`"],
            ),
            ("SELECT '''; ' ; x", vec!["SELECT '''; '", "x"]),
            // Only an E string has backslash escapes.
            (r"SELECT E'\'; '", vec![r"SELECT E'\'; '"]),
            (r"SELECT '\'; x", vec![r"SELECT '\'", "x"]),
            // A number gives the `e` back, which then starts an E string.
            (r"SELECT 1e'\'; '", vec![r"SELECT 1e'\'; '"]),
            (r"SELECT 1E5'\'; x", vec![r"SELECT 1E5'\'", "x"]),
            // Block comments nest.
            ("SELECT 1 /* /* ; */ ; */ ; x", vec!["SELECT 1", "x"]),
            (
                "SELECT $$;$$, $t$;'$t$; x",
                vec!["SELECT $$;$$, $t$;'$t$", "x"],
            ),
            // `$` carries on a word, not a number.
            ("SELECT a$$; x", vec!["SELECT a$$", "x"]),
            ("SELECT 1$$;$$", vec!["SELECT 1$$;$$"]),
            ("SELECT $1; x", vec!["SELECT $1", "x"]),
            ("SELECT 1 --;\n; x", vec!["SELECT 1", "x"]),
            ("SELECT 1 --;\r; x", vec!["SELECT 1", "x"]),
            // A no-break space is a space to DuckDB, so this `E` stands alone.
            ("SELECT\u{a0}E'\\'; '", vec!["SELECT\u{a0}E'\\'; '"]),
        ] {
            assert_eq!(texts(sql), expected, "{sql:?}");
        }
    }

    fn one(sql: &str) -> super::Statement {
        let mut all = statements(sql);
        assert_eq!(all.len(), 1, "{sql:?}");
        all.remove(0)
    }

    #[test]
    fn statements_that_load_code_are_known_by_their_words() {
        for sql in [
            "INSTALL httpfs",
            "force install httpfs",
            "/* x */ Load 'a.duckdb_extension'",
            "UPDATE EXTENSIONS",
            "update extensions (httpfs, json)",
            "CREATE EXTENSION REPOSITORY r 'https://example.invalid'",
            "CREATE OR REPLACE EXTENSION REPOSITORY r",
            "DROP EXTENSION REPOSITORY r",
        ] {
            assert!(one(sql).loads_code(), "{sql}");
        }
        for sql in [
            "UPDATE extensions SET a = 1",
            "CREATE TABLE extension (a int)",
            "SELECT 'INSTALL httpfs'",
            "DROP TABLE load",
            "\"load\"",
        ] {
            assert!(!one(sql).loads_code(), "{sql}");
        }
    }

    #[test]
    fn transaction_statements_are_known_in_each_form_duckdb_has() {
        for (sql, expected) in [
            ("BEGIN", Some(Control::Begin)),
            ("start transaction", Some(Control::Begin)),
            ("BEGIN WORK READ ONLY", Some(Control::Begin)),
            ("BEGIN READ WRITE", Some(Control::BeginWriting)),
            ("START TRANSACTION READ WRITE", Some(Control::BeginWriting)),
            ("COMMIT", Some(Control::End)),
            ("end transaction", Some(Control::End)),
            ("ROLLBACK WORK", Some(Control::End)),
            ("abort", Some(Control::End)),
            ("BEGIN SELECT", None),
            ("COMMIT PREPARED 'x'", None),
            ("BEGIN READ ONLY extra", None),
            ("SELECT 1", None),
        ] {
            assert_eq!(one(sql).control(), expected, "{sql}");
        }
    }

    #[test]
    fn what_stands_in_quotes_is_read_as_duckdb_reads_it() {
        let sql = "SELECT 'a''b', E'c\\'d\\/e', \"f\"\"g\", `h`, $$i'j$$, $t$k$t$, N'l', x, 1, $1 -- 'no'";
        assert_eq!(
            one(sql).quoted(sql),
            ["a'b", "c'd/e", "f\"g", "h", "i'j", "k", "l"]
        );
        assert!(one("ATTACH 'x'").attaches());
        assert!(!one("PREPARE p AS ATTACH 'x'").attaches());
    }

    #[test]
    fn imports_are_known_as_scripts_of_their_own() {
        for sql in [
            "IMPORT DATABASE 'dir'",
            "PRAGMA import_database('dir')",
            "PRAGMA \"import_database\"('dir')",
            "PREPARE p AS PRAGMA import_database('dir')",
        ] {
            assert!(one(sql).runs_a_script_from_disk(), "{sql}");
        }
        for sql in ["PRAGMA version", "EXPORT DATABASE 'dir'", "SELECT 'IMPORT'"] {
            assert!(!one(sql).runs_a_script_from_disk(), "{sql}");
        }
    }
}

#[cfg(test)]
mod error_tests {
    use super::db_error;

    /// DuckDB's JSON, with `subtype` as `error_subtype` and `object` as `type` when given.
    fn json(kind: &str, said: &str, subtype: &str, object: &str) -> String {
        let mut json = serde_json::json!({"exception_type": kind, "exception_message": said});
        for (name, value) in [("error_subtype", subtype), ("type", object)] {
            if !value.is_empty() {
                json[name] = value.into();
            }
        }
        json.to_string()
    }

    #[test]
    fn a_kind_written_before_the_json_is_passed_over() {
        let said = r#"Binder Error: {"exception_type":"Binder","exception_message":"Referenced column \"nope\" not found in FROM clause!","position":"7","error_subtype":"COLUMN_NOT_FOUND"}"#;
        let e = db_error(said, "select nope", 0);
        assert_eq!((e.sqlstate.as_str(), e.position), ("42703", Some(8)));
        assert_eq!(
            e.message,
            "Referenced column \"nope\" not found in FROM clause!"
        );
        let plain = db_error("Parser Error: no { here", "x", 0);
        assert_eq!(plain.message, "Parser Error: no { here");
    }

    #[test]
    fn duckdbs_errors_get_a_sqlstate_and_their_own_type() {
        // The messages are DuckDB 2.0.1's own.
        for (kind, said, subtype, object, sqlstate) in [
            (
                "Constraint",
                "Duplicate key \"id: 1\" violates primary key constraint.",
                "",
                "",
                "23505",
            ),
            (
                "Constraint",
                "Duplicate key \"u: 1\" violates unique constraint.",
                "",
                "",
                "23505",
            ),
            (
                "Constraint",
                "Violates foreign key constraint because key \"id: 9\" does not exist in the referenced table",
                "",
                "",
                "23503",
            ),
            (
                "Constraint",
                "Violates foreign key constraint because key \"p: 1\" is still referenced by a foreign key in a different table.",
                "",
                "",
                "23503",
            ),
            (
                "Constraint",
                "NOT NULL constraint failed: p.n",
                "",
                "",
                "23502",
            ),
            (
                "Constraint",
                "CHECK constraint failed on table \"p\" with expression CHECK((n > 0))",
                "",
                "",
                "23514",
            ),
            (
                "Catalog",
                "Table with name nope does not exist!",
                "MISSING_ENTRY",
                "Table",
                "42P01",
            ),
            (
                "Catalog",
                "Table with name \"a.b.t\" does not exist because schema \"a.b\" does not exist.",
                "",
                "",
                "42P01",
            ),
            (
                "Catalog",
                "Scalar Function with name nope does not exist!",
                "MISSING_ENTRY",
                "Scalar Function",
                "42704",
            ),
            (
                "Catalog",
                "unrecognized configuration parameter \"nope\"",
                "MISSING_ENTRY",
                "configuration parameter",
                "42704",
            ),
            (
                "Catalog",
                "Table with name \"p\" already exists!",
                "ENTRY_ALREADY_EXISTS",
                "Table",
                "42P07",
            ),
            (
                "Binder",
                "Referenced column \"nope\" not found in FROM clause!",
                "COLUMN_NOT_FOUND",
                "",
                "42703",
            ),
            (
                "Binder",
                "Values list \"x\" does not have a column named \"nope\"",
                "",
                "",
                "42703",
            ),
            (
                "Binder",
                "Could not choose a best candidate function",
                "",
                "",
                "XX000",
            ),
            (
                "Parser",
                "syntax error at or near \"SELEC\"",
                "SYNTAX_ERROR",
                "",
                "42601",
            ),
            ("INTERRUPT", "Interrupted!", "", "", "57014"),
            // A commit's own failures have no subtype, so what they say comes first.
            (
                "TransactionContext",
                "Failed to commit: PRIMARY KEY or UNIQUE constraint violation: duplicate key \"conflict\"",
                "",
                "",
                "23505",
            ),
            ("TransactionContext", "Conflict on update!", "", "", "40001"),
            (
                "TransactionContext",
                "Failed to commit: write-write conflict on key: \"7\"",
                "",
                "",
                "40001",
            ),
            (
                "TransactionContext",
                "Current transaction is aborted (please ROLLBACK)",
                "",
                "",
                "25P02",
            ),
            (
                "TransactionContext",
                "Cannot write to database \"a\" - transaction is launched in read-only mode",
                "",
                "",
                "25006",
            ),
            (
                "Invalid Input",
                "Cannot execute statement of type \"INSERT\" on database \"ro\" which is attached in read-only mode!",
                "",
                "",
                "25006",
            ),
            (
                "Conversion",
                "Could not convert string 'x' to INT32",
                "",
                "",
                "22P02",
            ),
            (
                "IO",
                "No files found that match the pattern \"/nope/nope.csv\"",
                "",
                "",
                "58030",
            ),
            ("Permission", "Cannot access file", "", "", "42501"),
            ("Invalid Input", "mine", "", "", "XX000"),
        ] {
            let json = json(kind, said, subtype, object);
            let error = db_error(&json, "SELECT 1", 0);
            assert_eq!(error.sqlstate, sqlstate, "{json}");
            assert_eq!(error.message, said);
            assert_eq!(
                error.detail.as_deref(),
                Some(&*format!("DuckDB {kind} error"))
            );
        }
    }

    #[test]
    fn a_position_is_counted_in_characters_of_the_statement_the_user_wrote() {
        let at = |offset: &str, sql: &str, prefix: usize| {
            let json = format!(
                r#"{{"exception_type":"Binder","exception_message":"x","position":"{offset}"}}"#
            );
            db_error(&json, sql, prefix).position
        };
        // DuckDB counts bytes: `é` is two.
        let sql = "select 'é', nope from (select 1 a)";
        assert_eq!(at("13", sql, 0), Some(13));
        assert_eq!(at("0", sql, 0), Some(1));
        // What SaveSlot put before the statement is not the user's.
        assert_eq!(at("20", sql, 7), Some(13));
        assert_eq!(at("3", sql, 7), None);
        // Past the end, inside a character, or no number at all.
        assert_eq!(at("99", sql, 0), None);
        assert_eq!(at("9", sql, 0), None);
        assert_eq!(at("x", sql, 0), None);
    }

    #[test]
    fn text_that_is_not_json_is_the_message() {
        let error = db_error("Catalog Error: no such thing", "SELECT 1", 0);
        assert_eq!(error.message, "Catalog Error: no such thing");
        assert_eq!(error.sqlstate, "XX000");
        assert_eq!(error.detail, None);
    }

    #[test]
    fn enum_labels_are_read_as_duckdb_writes_them() {
        // Only a quote is doubled: a backslash is an ordinary character, unlike in MySQL.
        assert_eq!(
            super::enum_labels(r"ENUM('a', 'it''s', 'b\c', 'd,e', '')"),
            ["a", "it's", r"b\c", "d,e", ""]
        );
        for other in ["VARCHAR", "ENUM('a')[]", "STRUCT(e ENUM('a'))", "ENUM("] {
            assert!(super::enum_labels(other).is_empty(), "{other}");
        }
    }
}
