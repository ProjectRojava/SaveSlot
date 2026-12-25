//! One spelling per expression (ADR-058 §4), so that two servers' renderings of the same default,
//! check or view compare equal. It errs towards "different": anything it does not equate shows as
//! a change rather than being hidden.

use std::collections::BTreeSet;

use saveslot_core::sql::tokenize;

/// Words a type name can continue with (`timestamp with time zone`, `character varying`).
const TYPE_WORDS: [&str; 6] = ["varying", "precision", "with", "without", "time", "zone"];

fn is_literal(token: &str) -> bool {
    token.starts_with('\'')
        || token.starts_with(|c: char| c.is_ascii_digit())
        || matches!(token, "null" | "true" | "false")
}

/// Whether the parenthesis at `open` closes at `close`.
fn matching(tokens: &[String], open: usize, close: usize) -> bool {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().take(close + 1).skip(open) {
        match t.as_str() {
            "(" => depth += 1,
            ")" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i == close;
                }
            }
            _ => {}
        }
    }
    false
}

/// Removes `( … )` that only separates one operand of `AND`/`OR` from the next: every other
/// operator binds tighter, so a group without `AND`/`OR` of its own means the same without them.
fn without_operand_parentheses(tokens: &mut Vec<String>) {
    let starts = |t: Option<&String>| {
        t.is_none_or(|t| matches!(t.as_str(), "where" | "and" | "or" | "on" | "having"))
    };
    let ends = |t: Option<&String>| {
        t.is_none_or(|t| {
            matches!(
                t.as_str(),
                "and" | "or" | ";" | "group" | "order" | "having" | "limit" | "window" | "union"
            )
        })
    };
    let mut open = 0;
    while open < tokens.len() {
        if tokens[open] == "("
            && starts(open.checked_sub(1).and_then(|i| tokens.get(i)))
            && let Some(close) = (open + 1..tokens.len()).find(|&c| matching(tokens, open, c))
            && ends(tokens.get(close + 1))
            && !tokens[open + 1..close]
                .iter()
                .any(|t| matches!(t.as_str(), "and" | "or" | "select" | ","))
        {
            tokens.remove(close);
            tokens.remove(open);
            continue;
        }
        open += 1;
    }
}

/// Comments, spacing, the case of unquoted words, casts on literals and redundant parentheses
/// removed; `!=` written as `<>`.
pub fn normalize_expression(expression: &str) -> String {
    normalize(words(expression))
}

/// The query of a view's definition, without the `CREATE VIEW … AS` some sources put before it
/// or the `;` after it.
pub(crate) fn view_query(definition: &str) -> &str {
    let text = definition.trim().trim_end_matches(';').trim_end();
    let tokens = tokenize(text);
    let word = |range: &std::ops::Range<usize>| text.get(range.clone()).unwrap_or_default();
    let create = tokens
        .first()
        .is_some_and(|t| word(&t.range).eq_ignore_ascii_case("create"));
    if !create {
        return text;
    }
    let mut depth = 0i32;
    for t in &tokens {
        match word(&t.range) {
            "(" => depth += 1,
            ")" => depth -= 1,
            w if depth == 0 && w.eq_ignore_ascii_case("as") => {
                return text.get(t.range.end..).unwrap_or(text).trim_start();
            }
            _ => {}
        }
    }
    text
}

/// [`normalize_expression`] for a view's text, without the names of its own database and schema
/// in front of what it reads, and without its only table's name in front of the columns: servers
/// differ in whether they write them.
pub(crate) fn normalize_view(definition: &str, database: &str, schema: &str) -> String {
    let mut tokens = words(view_query(definition));
    without_qualifiers(&mut tokens, &[database, schema]);
    without_only_table(&mut tokens);
    normalize(tokens)
}

/// Removes the name of the only table a query reads from in front of its columns. PostgreSQL
/// before 16 writes a view of one table as `SELECT t.id FROM t`, later versions as `SELECT id`.
/// With a second table or a subquery the name can carry meaning, so nothing is removed, and with
/// one it stays wherever it can mean something else. In doubt two views differ.
fn without_only_table(tokens: &mut Vec<String>) {
    let word = |i: usize| tokens.get(i).map(String::as_str);
    let ends = |t: Option<&str>| {
        t.is_none_or(|t| {
            matches!(
                t,
                "where"
                    | "group"
                    | "order"
                    | "having"
                    | "limit"
                    | "offset"
                    | "fetch"
                    | "window"
                    | "for"
                    | ";"
            )
        })
    };
    if tokens.iter().filter(|t| *t == "select").count() != 1 {
        return;
    }
    let mut depth = 0usize;
    let mut clauses = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            // `IS DISTINCT FROM` is a comparison.
            "from" if depth == 0 && (i == 0 || tokens[i - 1] != "distinct") => clauses.push(i),
            _ => {}
        }
    }
    let [from] = clauses[..] else { return };
    let mut name = from + 1;
    if word(name) == Some("only") {
        name += 1;
    }
    while word(name + 1) == Some(".") {
        name += 2;
    }
    // An alias replaces the table's name. A word that is no alias (`JOIN`, `TABLESAMPLE`) or a
    // `,` or `(` is not followed by the end of the clause, and stops this below.
    let mut next = name + 1;
    if word(next) == Some("as") {
        next += 1;
    }
    if !ends(word(next)) {
        name = next;
        next += 1;
    }
    let Some(name) = tokens.get(name).cloned() else {
        return;
    };
    if !ends(word(next)) {
        return;
    }
    let aliases = output_aliases(tokens, from);
    let sorting = order_by(tokens, next);
    let distinct_on = distinct_on(tokens);
    let removable = |i: usize| {
        // What the query reads from: a schema can have the table's name.
        if (from..next).contains(&i) || word(i) != Some(name.as_str()) || word(i + 1) != Some(".") {
            return false;
        }
        let before = i.checked_sub(1).and_then(word);
        // `x::t.kind`, `CAST(x AS t.kind)`, `COLLATE t.de`: a schema again.
        if matches!(before, Some("." | "::" | "as" | "collate")) {
            return false;
        }
        // Not a name (`t.*`, `OPERATOR(t.+)`), a function, or the type of a literal.
        let is_name = |t: &str| t.starts_with(|c: char| c.is_alphabetic() || "_\"`".contains(c));
        let Some(column) = word(i + 2).filter(|t| is_name(t)) else {
            return false;
        };
        if word(i + 3).is_some_and(|t| t == "(" || t.starts_with('\'')) {
            return false;
        }
        // Without the table's name these two mean the output column of that name.
        !(aliases.contains(column) && (i >= sorting || distinct_on.contains(&i)))
    };
    let names: BTreeSet<usize> = (0..tokens.len()).filter(|i| removable(*i)).collect();
    let mut i = 0;
    tokens.retain(|_| {
        let gone = names.contains(&i) || (i > 0 && names.contains(&(i - 1)));
        i += 1;
        !gone
    });
}

/// The names the query up to `from` gives to something other than the column of that name.
fn output_aliases(tokens: &[String], from: usize) -> BTreeSet<String> {
    let start = tokens
        .iter()
        .position(|t| t == "select")
        .map_or(0, |i| i + 1);
    let mut aliases = BTreeSet::new();
    let mut item: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    let end = std::iter::once(",");
    for t in tokens[start.min(from)..from]
        .iter()
        .map(String::as_str)
        .chain(end)
    {
        match t {
            "(" | "[" => depth += 1,
            ")" | "]" => depth = depth.saturating_sub(1),
            "," if depth == 0 => {
                let item_only = match item[..] {
                    ["distinct" | "all", ref rest @ ..] => rest,
                    ref all => all,
                };
                match item_only {
                    // A column, with or without its table and under its own name.
                    [] | [_] | [.., ".", _] => {}
                    [a, "as", b] | [_, ".", a, "as", b] if a == b => {}
                    [.., alias] => {
                        aliases.insert((*alias).to_owned());
                    }
                }
                item.clear();
                continue;
            }
            _ => {}
        }
        item.push(t);
    }
    aliases
}

/// Where the query's own `ORDER BY` starts, after its `FROM` item; the end if it has none.
fn order_by(tokens: &[String], after: usize) -> usize {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(after) {
        match t.as_str() {
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            "order" if depth == 0 => return i,
            _ => {}
        }
    }
    tokens.len()
}

/// The list of a `SELECT DISTINCT ON (…)`.
fn distinct_on(tokens: &[String]) -> std::ops::Range<usize> {
    let start = tokens
        .windows(4)
        .position(|w| w[0] == "select" && w[1] == "distinct" && w[2] == "on" && w[3] == "(");
    let Some(start) = start.map(|i| i + 4) else {
        return 0..0;
    };
    let mut depth = 1usize;
    for (i, t) in tokens.iter().enumerate().skip(start) {
        match t.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return start..i;
        }
    }
    start..tokens.len()
}

/// The tokens of `expression`: no comments or spacing, unquoted words in lower case.
fn words(expression: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for t in tokenize(expression) {
        let text = &expression[t.range];
        if text.trim().is_empty() || text.starts_with("--") || text.starts_with("/*") {
            continue;
        }
        if text.starts_with(['\'', '"', '`', '$']) {
            tokens.push(text.to_owned());
        } else if text.chars().all(|c| "()[],;.".contains(c)) {
            tokens.extend(text.chars().map(String::from));
        } else if text == "!=" {
            tokens.push("<>".to_owned());
        } else {
            tokens.push(text.to_ascii_lowercase());
        }
    }
    tokens
}

/// Removes `name .` for each of `qualifiers`.
fn without_qualifiers(tokens: &mut Vec<String>, qualifiers: &[&str]) {
    let own = |t: &str| {
        qualifiers.iter().any(|q| {
            t.strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .map_or_else(|| t == q.to_ascii_lowercase(), |quoted| quoted == *q)
        })
    };
    let mut i = 0;
    while i + 1 < tokens.len() {
        if tokens[i + 1] == "." && own(&tokens[i]) {
            tokens.drain(i..i + 2);
        } else {
            i += 1;
        }
    }
}

fn normalize(tokens: Vec<String>) -> String {
    // `'x'::text`, CockroachDB's `'x':::STRING`.
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        // A lone `:` is an array slice, not a cast.
        let cast = token.starts_with("::");
        if cast && out.last().is_some_and(|l| is_literal(l)) {
            while tokens.get(i).is_some_and(|t| t.starts_with(':')) {
                i += 1;
            }
            i += 1; // the type's first word
            while tokens
                .get(i)
                .is_some_and(|t| TYPE_WORDS.contains(&t.as_str()) || t == "[" || t == "]")
            {
                i += 1;
            }
            if tokens.get(i).is_some_and(|t| t == "(") {
                while tokens.get(i).is_some_and(|t| t != ")") {
                    i += 1;
                }
                i += 1;
            }
            continue;
        }
        out.push(token.clone());
        i += 1;
    }
    while out.last().is_some_and(|t| t == ";") {
        out.pop();
    }
    let mut start = 0;
    let mut end = out.len();
    while end - start >= 2 && out[start] == "(" && matching(&out, start, end - 1) {
        start += 1;
        end -= 1;
    }
    // `(x) > 0` and `x > 0`: parentheses around a lone name or literal say nothing.
    let mut flat: Vec<&str> = Vec::with_capacity(end - start);
    for t in &out[start..end] {
        let n = flat.len();
        let call = n >= 3
            && flat[n - 3]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"');
        if t == ")" && n >= 2 && flat[n - 2] == "(" && !call {
            let inner = flat[n - 1];
            flat.truncate(n - 2);
            flat.push(inner);
        } else {
            flat.push(t);
        }
    }
    let mut flat: Vec<String> = flat.into_iter().map(str::to_owned).collect();
    without_operand_parentheses(&mut flat);
    flat.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_servers_spellings_of_one_expression_are_equal() {
        for (a, b) in [
            ("'n/a'::text", "'n/a':::STRING"),
            ("((qty > 0))", "qty>0"),
            ("((qty)::integer > 0)", "((qty)::INTEGER > 0)"),
            ("0:::INT8", "0"),
            ("NOW() -- when", "now ()"),
            ("'x'::character varying(10)", "'x'"),
        ] {
            assert_eq!(
                normalize_expression(a),
                normalize_expression(b),
                "{a} vs {b}"
            );
        }
    }

    #[test]
    fn a_views_text_from_two_servers_is_equal() {
        let pg = "CREATE VIEW s.v AS\n SELECT t.id\n   FROM t\n     JOIN p ON p.a = t.p\n  \
                  WHERE t.qty > 0 AND t.name <> 'x'::text;";
        let crdb = "CREATE VIEW s.v AS SELECT t.id FROM db.s.t JOIN db.s.p ON p.a = t.p \
                    WHERE (t.qty > 0) AND (t.name != 'x');";
        assert_eq!(
            normalize_view(pg, "other", "s"),
            normalize_view(crdb, "db", "s")
        );
        assert_ne!(
            normalize_view("SELECT a FROM elsewhere.t", "db", "s"),
            normalize_view("SELECT a FROM t", "db", "s")
        );
    }

    #[test]
    fn a_view_of_one_table_is_equal_with_and_without_its_name_on_columns() {
        let n = |sql: &str| normalize_view(sql, "db", "s");
        for (a, b) in [
            ("SELECT t2.id FROM t2", "SELECT id FROM t2"),
            ("SELECT t2.id FROM s.t2;", "SELECT id FROM t2"),
            (
                "SELECT x.id FROM t2 x WHERE x.id > 0",
                "SELECT id FROM t2 x WHERE id > 0",
            ),
            ("SELECT \"T\".id FROM \"T\"", "SELECT id FROM \"T\""),
            (
                "SELECT t.a FROM t WHERE t.a IS DISTINCT FROM t.b",
                "SELECT a FROM t WHERE a IS DISTINCT FROM b",
            ),
            (
                "SELECT t.id AS id, -t.a AS a FROM t ORDER BY t.id, t.b",
                "SELECT id AS id, -a AS a FROM t ORDER BY id, b",
            ),
            // Newer servers write the name exactly where it carries meaning.
            (
                "SELECT -t.a AS a FROM t ORDER BY t.a",
                "SELECT -a AS a FROM t ORDER BY t.a",
            ),
        ] {
            assert_eq!(n(a), n(b), "{a} vs {b}");
        }
        for (a, b) in [
            (
                "SELECT a.id FROM a JOIN b ON a.id = b.id",
                "SELECT id FROM a JOIN b ON a.id = b.id",
            ),
            ("SELECT t.id FROM t, u", "SELECT id FROM t, u"),
            (
                "SELECT t.id FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.id = t.id)",
                "SELECT t.id FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.id = id)",
            ),
            ("SELECT t.f(id) FROM t", "SELECT f(id) FROM t"),
            ("SELECT id FROM t", "SELECT id FROM u"),
            ("SELECT t.id FROM t", "SELECT t.qty FROM t"),
            // The table's name is also a schema's.
            ("SELECT id FROM audit.audit", "SELECT id FROM s.audit"),
            (
                "SELECT audit.id FROM audit.log audit",
                "SELECT audit.id FROM s.log audit",
            ),
            (
                "SELECT kind::audit.kind FROM audit",
                "SELECT kind::s.kind FROM audit",
            ),
            (
                "SELECT CAST(kind AS audit.kind) FROM audit",
                "SELECT CAST(kind AS s.kind) FROM audit",
            ),
            (
                "SELECT audit.kind 'x' FROM audit",
                "SELECT s.kind 'x' FROM audit",
            ),
            (
                "SELECT id FROM audit ORDER BY id COLLATE audit.de",
                "SELECT id FROM audit ORDER BY id COLLATE s.de",
            ),
            (
                "SELECT a OPERATOR(audit.+) b FROM audit",
                "SELECT a OPERATOR(s.+) b FROM audit",
            ),
            // A bare name here means the output column, a qualified one the table's.
            (
                "SELECT -a AS a FROM t ORDER BY a LIMIT 1",
                "SELECT -a AS a FROM t ORDER BY t.a LIMIT 1",
            ),
            (
                "SELECT -a a FROM t ORDER BY a LIMIT 1",
                "SELECT -a a FROM t ORDER BY t.a LIMIT 1",
            ),
            (
                "SELECT DISTINCT ON (a) b AS a FROM t",
                "SELECT DISTINCT ON (t.a) b AS a FROM t",
            ),
        ] {
            assert_ne!(n(a), n(b), "{a} vs {b}");
        }
    }

    #[test]
    fn real_differences_survive() {
        for (a, b) in [
            ("'A'", "'a'"),
            ("\"Col\"", "col"),
            ("(a + b) * c", "a + b * c"),
            ("f(x)", "f x"),
            ("a[1:2]", "a[1]"),
            ("x AND (a OR b)", "x AND a OR b"),
            ("NOT (a = b)", "NOT a = b"),
            ("a::text", "a"),
        ] {
            assert_ne!(
                normalize_expression(a),
                normalize_expression(b),
                "{a} vs {b}"
            );
        }
    }
}

/// A MySQL or MariaDB column type in one spelling, so that `int(11)`, `INTEGER` and `int` are the
/// same type to the comparison. The display width of an integer means nothing (MySQL 8 dropped it)
/// unless it is `tinyint(1)`, the way both servers write a boolean, or the column is `ZEROFILL`.
/// Case matters only inside `enum` and `set` lists. MariaDB writes `JSON` as `LONGTEXT`.
pub(crate) fn normalize_mysql_type(type_name: &str, mariadb: bool) -> String {
    // Split the argument list off, so that quoted values keep their case.
    let (head, args, tail) = match type_name.split_once('(') {
        Some((head, rest)) => match rest.rsplit_once(')') {
            Some((args, tail)) => (head, Some(args), tail),
            None => (type_name, None, ""),
        },
        None => (type_name, None, ""),
    };
    let words = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase()
    };
    let (mut base, tail) = (words(head), words(tail));
    let quoted = args.is_some_and(|a| a.contains('\''));
    let mut args: Option<String> = args.map(|a| {
        if quoted {
            a.trim().to_owned()
        } else {
            a.split_whitespace().collect()
        }
    });
    base = match base.as_str() {
        "integer" | "int4" => "int".into(),
        "int1" => "tinyint".into(),
        "int2" => "smallint".into(),
        "int3" | "middleint" => "mediumint".into(),
        "int8" => "bigint".into(),
        "numeric" | "dec" | "fixed" => "decimal".into(),
        "double precision" | "real" => "double".into(),
        "bool" | "boolean" => {
            args = Some("1".into());
            "tinyint".into()
        }
        "json" if mariadb => "longtext".into(),
        other => other.to_owned(),
    };
    let zerofill = tail.contains("zerofill");
    let integer = matches!(
        base.as_str(),
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint"
    );
    if integer && !zerofill && !(base == "tinyint" && args.as_deref() == Some("1")) {
        args = None;
    }
    // What a bare type means, so a form that leaves it out compares equal to the server's text.
    if args.is_none() {
        args = match base.as_str() {
            "decimal" => Some("10,0".into()),
            "char" | "bit" => Some("1".into()),
            _ => None,
        };
    }
    let mut out = base;
    if let Some(a) = args {
        out.push_str(&format!("({a})"));
    }
    if !tail.is_empty() {
        out.push(' ');
        out.push_str(&tail);
    }
    out
}

/// A MySQL or MariaDB default or `ON UPDATE` expression: the spellings of the current time are one,
/// and the word `NULL` is no default.
pub(crate) fn normalize_mysql_default(default: &str) -> Option<String> {
    let text = default.trim();
    if text.eq_ignore_ascii_case("null") {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let now = ["current_timestamp", "now", "localtime", "localtimestamp"]
        .into_iter()
        .find_map(|name| lower.strip_prefix(name));
    if let Some(rest) = now {
        let rest = rest.trim();
        let precision = match rest {
            "" | "()" => Some("0"),
            r => r
                .strip_prefix('(')
                .and_then(|r| r.strip_suffix(')'))
                .map(str::trim),
        };
        if let Some(p) = precision.filter(|p| p.bytes().all(|b| b.is_ascii_digit())) {
            return Some(if p.is_empty() || p == "0" {
                "current_timestamp".into()
            } else {
                format!("current_timestamp({p})")
            });
        }
    }
    Some(normalize_expression(text))
}

#[cfg(test)]
mod mysql_tests {
    use super::{normalize_mysql_default, normalize_mysql_type};

    #[test]
    fn integer_display_widths_mean_nothing_except_tinyint_one_and_zerofill() {
        for (a, b) in [
            ("int(11)", "int"),
            ("INTEGER", "int"),
            ("bigint(20) unsigned", "bigint unsigned"),
            ("int(10) UNSIGNED", "int unsigned"),
            ("bool", "tinyint(1)"),
            ("boolean", "tinyint(1)"),
            ("numeric(10, 2)", "decimal(10,2)"),
            ("decimal", "decimal(10,0)"),
            ("double precision", "double"),
            ("char", "char(1)"),
        ] {
            assert_eq!(
                normalize_mysql_type(a, false),
                normalize_mysql_type(b, false),
                "{a} / {b}"
            );
        }
        assert_ne!(
            normalize_mysql_type("tinyint(1)", false),
            normalize_mysql_type("tinyint", false)
        );
        assert_ne!(
            normalize_mysql_type("int(5) zerofill", false),
            normalize_mysql_type("int zerofill", false)
        );
        assert_ne!(
            normalize_mysql_type("int unsigned", false),
            normalize_mysql_type("int", false)
        );
    }

    #[test]
    fn enum_values_keep_their_case_and_json_is_longtext_on_mariadb_only() {
        assert_eq!(
            normalize_mysql_type("ENUM('A','b')", false),
            "enum('A','b')"
        );
        assert_ne!(
            normalize_mysql_type("enum('A','b')", false),
            normalize_mysql_type("enum('a','b')", false)
        );
        assert_eq!(normalize_mysql_type("json", true), "longtext");
        assert_eq!(normalize_mysql_type("json", false), "json");
    }

    #[test]
    fn the_current_time_has_one_spelling_and_null_is_nothing() {
        for same in [
            "CURRENT_TIMESTAMP",
            "current_timestamp()",
            "now()",
            "NOW(0)",
            "localtime",
        ] {
            assert_eq!(
                normalize_mysql_default(same).as_deref(),
                Some("current_timestamp"),
                "{same}"
            );
        }
        assert_eq!(
            normalize_mysql_default("NOW(3)").as_deref(),
            Some("current_timestamp(3)")
        );
        assert_eq!(normalize_mysql_default("NULL"), None);
        assert_eq!(normalize_mysql_default("'now'").as_deref(), Some("'now'"));
    }
}
