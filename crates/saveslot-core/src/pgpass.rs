//! `.pgpass` / `pgpass.conf` parsing and lookup (the libpq format).
//!
//! Each line is `hostname:port:database:username:password`; `*` in the first four fields matches
//! anything; `\:` and `\\` escape a colon and a backslash; lines starting with `#` are comments.
//! The first matching line wins.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgPassEntry {
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password: String,
}

/// Split one line into fields, honouring `\:` and `\\`. `None` when it does not have five fields.
fn split_fields(line: &str) -> Option<[String; 5]> {
    let mut fields: Vec<String> = Vec::with_capacity(5);
    let mut cur = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(n) => cur.push(n),
                None => cur.push('\\'),
            },
            ':' if fields.len() < 4 => fields.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    fields.push(cur);
    fields.try_into().ok()
}

pub fn parse_pgpass(text: &str) -> Vec<PgPassEntry> {
    text.lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .filter_map(split_fields)
        .map(|[host, port, database, user, password]| PgPassEntry {
            host,
            port,
            database,
            user,
            password,
        })
        .collect()
}

fn matches(field: &str, value: &str) -> bool {
    field == "*" || field == value
}

/// The password of the first line that matches. A `localhost` line also matches the loopback
/// addresses, as libpq does for local connections.
pub fn find_password<'a>(
    entries: &'a [PgPassEntry],
    host: &str,
    port: u16,
    database: &str,
    user: &str,
) -> Option<&'a str> {
    let port = port.to_string();
    let loopback = matches!(host, "127.0.0.1" | "::1");
    entries
        .iter()
        .find(|e| {
            (matches(&e.host, host) || (loopback && e.host == "localhost"))
                && matches(&e.port, &port)
                && matches(&e.database, database)
                && matches(&e.user, user)
        })
        .map(|e| e.password.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
# a comment
db.example.com:5432:app:alice:s3cret
*:*:*:bob:bobs\\:pw\\\\x
localhost:26257:defaultdb:root:rootpw
\r
broken line without enough fields
*:*:*:*:fallback
";

    #[test]
    fn lines_are_parsed_with_escapes_and_comments_skipped() {
        let e = parse_pgpass(FILE);
        assert_eq!(e.len(), 4, "{e:?}");
        assert_eq!(e[1].password, "bobs:pw\\x");
        assert_eq!(e[0].host, "db.example.com");
    }

    #[test]
    fn the_first_matching_line_wins_and_wildcards_match() {
        let e = parse_pgpass(FILE);
        let f = |h: &str, p: u16, d: &str, u: &str| find_password(&e, h, p, d, u);
        assert_eq!(f("db.example.com", 5432, "app", "alice"), Some("s3cret"));
        assert_eq!(f("anywhere", 1, "x", "bob"), Some("bobs:pw\\x"));
        assert_eq!(f("db.example.com", 5432, "app", "carol"), Some("fallback"));
        assert_eq!(f("db.example.com", 5433, "app", "alice"), Some("fallback"));
        assert_eq!(f("127.0.0.1", 26257, "defaultdb", "root"), Some("rootpw"));
        assert_eq!(f("[::1]", 26257, "defaultdb", "root"), Some("fallback"));
    }

    #[test]
    fn no_match_is_none() {
        let e = parse_pgpass("h:5432:d:u:p\n");
        assert_eq!(find_password(&e, "h", 5432, "d", "other"), None);
        assert_eq!(find_password(&[], "h", 1, "d", "u"), None);
    }

    #[test]
    fn a_password_may_contain_colons_after_the_fourth_field() {
        let e = parse_pgpass("h:5432:d:u:pa:ss:word\n");
        assert_eq!(e[0].password, "pa:ss:word");
    }
}
