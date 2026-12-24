//! How the diff reads MySQL and MariaDB (phase 16h): two schemas of the same server family are
//! equal when the servers would report the same, whatever the text of the model that was typed or
//! read from a file says. Types, defaults and identifiers have more than one spelling; options a
//! form leaves out are the database's own.

use saveslot_model::{Column, TableBody};

use super::{ColumnChange, Compare, norm};
use crate::normalize::{normalize_mysql_default, normalize_mysql_type};

/// `text` as [`norm`] reads it, and for MySQL and MariaDB without the backticks around plain
/// names: the servers quote every identifier they report, a hand-written text does not.
pub(super) fn mysql_aware(text: &str, mysql: bool) -> String {
    if mysql {
        norm(&unquote_identifiers(text))
    } else {
        norm(text)
    }
}

/// `` `name` `` is `name` where the name needs no quotes; strings and other quotes stay as they are.
fn unquote_identifiers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' | '"' => {
                out.push(c);
                while let Some((_, d)) = chars.next() {
                    out.push(d);
                    if d == '\\' {
                        if let Some((_, e)) = chars.next() {
                            out.push(e);
                        }
                    } else if d == c {
                        if chars.peek().is_some_and(|(_, n)| *n == c) {
                            out.extend(chars.next().map(|(_, n)| n));
                        } else {
                            break;
                        }
                    }
                }
            }
            '`' => {
                let rest = &text[at + 1..];
                match rest.find('`') {
                    Some(end)
                        if end > 0
                            && rest[..end]
                                .chars()
                                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                            // A doubled backtick is a name with a backtick in it: keep it quoted.
                            && !rest[end + 1..].starts_with('`') =>
                    {
                        out.push_str(&rest[..end]);
                        for _ in 0..=end {
                            chars.next();
                        }
                    }
                    _ => out.push(c),
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The type of `c` as the server states it: the `unsigned` flag counts as part of the text.
fn typed(c: &Column, mariadb: bool) -> String {
    let mut text = c.type_name.clone();
    if c.unsigned && !text.to_ascii_lowercase().contains("unsigned") {
        text.push_str(" unsigned");
    }
    normalize_mysql_type(&text, mariadb)
}

/// The collation a column ends up with: its own, else its table's. `None` when neither is known
/// (a form leaves it out), which stands for whatever the database gives.
fn collation<'a>(c: &'a Column, t: &'a TableBody) -> Option<String> {
    c.collation
        .as_deref()
        .filter(|c| !c.is_empty())
        .or_else(|| {
            t.mysql
                .as_ref()
                .map(|m| m.collation.as_str())
                .filter(|c| !c.is_empty())
        })
        .map(str::to_ascii_lowercase)
}

impl Compare<'_> {
    pub(super) fn mysql_column_changes(
        &self,
        (ta, tb): (&TableBody, &TableBody),
        a: &Column,
        b: &Column,
    ) -> Vec<ColumnChange> {
        let mariadb = self.left.engine == saveslot_core::EngineKind::MariaDb;
        let mut out = Vec::new();
        if typed(a, mariadb) != typed(b, mariadb) {
            out.push(ColumnChange::Type);
        }
        if a.nullable != b.nullable {
            out.push(ColumnChange::Nullability);
        }
        let default = |c: &Column| {
            c.default
                .as_deref()
                .and_then(normalize_mysql_default)
                .map(|d| mysql_aware(&d, true))
        };
        if default(a) != default(b) {
            out.push(ColumnChange::Default);
        }
        let generated = |c: &Column| {
            c.generated
                .as_ref()
                .map(|g| (mysql_aware(&g.expr, true), g.stored))
        };
        if generated(a) != generated(b) {
            out.push(ColumnChange::Generated);
        }
        if let (Some(x), Some(y)) = (collation(a, ta), collation(b, tb))
            && x != y
        {
            out.push(ColumnChange::Collation);
        }
        if !self.options.ignore_comments && a.comment != b.comment {
            out.push(ColumnChange::Comment);
        }
        let attributes = |c: &Column| {
            (
                c.auto_increment,
                c.on_update.as_deref().and_then(normalize_mysql_default),
                c.invisible,
            )
        };
        if attributes(a) != attributes(b) {
            out.push(ColumnChange::Attributes);
        }
        out
    }
}

/// Whether the options a table is declared with differ. A field a side does not say (a form left
/// it out, or the server did not report it) is the database's own and is no difference; the
/// `AUTO_INCREMENT` counter is state, not definition, and is never compared.
pub(super) fn options_differ(a: &TableBody, b: &TableBody) -> bool {
    let (Some(x), Some(y)) = (&a.mysql, &b.mysql) else {
        return false;
    };
    let differs = |p: &str, q: &str| !p.is_empty() && !q.is_empty() && !p.eq_ignore_ascii_case(q);
    differs(&x.engine, &y.engine)
        || differs(&x.charset, &y.charset)
        || differs(&x.collation, &y.collation)
        || differs(&x.row_format, &y.row_format)
}
