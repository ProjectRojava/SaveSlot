//! `~/.my.cnf`: the option file the MySQL and MariaDB clients read (the counterpart of
//! [`crate::pgpass`]). Parsing is pure: the caller supplies how a path is read, so tests need no
//! files and the store decides what a real read means.
//!
//! Only `[client]`, `[mysql]` and `[mariadb]` are read, later sections over earlier ones. Option
//! names SaveSlot does not use are listed (names only, never values: a value can be a secret).

use std::path::{Path, PathBuf};

/// `!include` nesting beyond this is ignored: a sane option file never goes this deep.
const MAX_INCLUDE_DEPTH: usize = 5;

/// The connection options an option file gives.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct MyCnf {
    pub user: Option<String>,
    pub password: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub socket: Option<String>,
    /// Option names found in the read sections that SaveSlot does not use, once each, as written
    /// with dashes (`ssl-mode`).
    pub ignored: Vec<String>,
}

// The password must not reach a log or a test report through a stray `{:?}`.
impl std::fmt::Debug for MyCnf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MyCnf")
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("host", &self.host)
            .field("port", &self.port)
            .field("socket", &self.socket)
            .field("ignored", &self.ignored)
            .finish()
    }
}

/// Read the option file at `start` and everything it includes.
///
/// `files` returns a file's text, or `None` when it cannot be read. For a directory named by
/// `!includedir` it returns the names of the files in it, one per line; the `*.cnf` ones are
/// read in name order.
pub fn parse_my_cnf(files: &dyn Fn(&Path) -> Option<String>, start: &Path) -> MyCnf {
    let mut cnf = MyCnf::default();
    Reader {
        files,
        cnf: &mut cnf,
        active: Vec::new(),
    }
    .file(start, 0);
    cnf
}

struct Reader<'a> {
    files: &'a dyn Fn(&Path) -> Option<String>,
    cnf: &'a mut MyCnf,
    /// The files being read, outermost first: a file that includes one of these closes a cycle.
    active: Vec<PathBuf>,
}

impl Reader<'_> {
    fn file(&mut self, path: &Path, depth: usize) {
        if depth > MAX_INCLUDE_DEPTH || self.active.iter().any(|p| p == path) {
            return;
        }
        let Some(text) = (self.files)(path) else {
            return;
        };
        self.active.push(path.to_path_buf());
        let dir = path.parent().unwrap_or(Path::new(""));
        let mut wanted = false;
        for raw in text.lines() {
            let line = raw.trim();
            // `!includedir` first: `!include` is its prefix.
            if let Some(target) = line.strip_prefix("!includedir") {
                self.directory(&dir.join(target.trim()), depth + 1);
            } else if let Some(target) = line.strip_prefix("!include") {
                self.file(&dir.join(target.trim()), depth + 1);
            } else if let Some(section) = section_name(line) {
                wanted = matches!(section, "client" | "mysql" | "mariadb");
            } else if wanted {
                self.option(line);
            }
        }
        self.active.pop();
    }

    fn directory(&mut self, dir: &Path, depth: usize) {
        let Some(listing) = (self.files)(dir) else {
            return;
        };
        let mut names: Vec<&str> = listing
            .lines()
            .map(str::trim)
            .filter(|n| n.ends_with(".cnf"))
            .collect();
        names.sort_unstable();
        for name in names {
            self.file(&dir.join(name), depth);
        }
    }

    fn option(&mut self, line: &str) {
        if line.starts_with('#') || line.starts_with(';') {
            return;
        }
        let (name, value) = match line.split_once('=') {
            Some((name, value)) => (name.trim().to_owned(), Some(unquote(&strip_comment(value)))),
            None => (strip_comment(line).trim().to_owned(), None),
        };
        let key = name.replace('_', "-").to_ascii_lowercase();
        let cnf = &mut *self.cnf;
        let used = match (key.as_str(), value) {
            ("user", Some(v)) => {
                cnf.user = Some(v);
                true
            }
            ("password", Some(v)) => {
                cnf.password = Some(v);
                true
            }
            ("host", Some(v)) => {
                cnf.host = Some(v);
                true
            }
            ("socket", Some(v)) => {
                cnf.socket = Some(v);
                true
            }
            ("port", Some(v)) => match v.trim().parse() {
                Ok(port) => {
                    cnf.port = Some(port);
                    true
                }
                Err(_) => false,
            },
            _ => false,
        };
        if !used && !key.is_empty() && !cnf.ignored.contains(&key) {
            cnf.ignored.push(key);
        }
    }
}

/// `[name]` on a line of its own.
fn section_name(line: &str) -> Option<&str> {
    let inner = line.strip_prefix('[')?;
    let end = inner.find(']')?;
    Some(inner[..end].trim())
}

/// The value without a trailing `#` comment. Like the servers' own reader, any `#` outside quotes
/// starts one, so a password with a `#` has to be quoted.
fn strip_comment(value: &str) -> String {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut out = String::new();
    for c in value.chars() {
        if (c == '\'' || c == '"') && !escaped {
            match quote {
                None => quote = Some(c),
                Some(q) if q == c => quote = None,
                Some(_) => {}
            }
        }
        if quote.is_none() && c == '#' {
            break;
        }
        escaped = quote.is_some() && c == '\\' && !escaped;
        out.push(c);
    }
    out
}

/// Trim, drop one pair of surrounding quotes and resolve the escapes the servers' reader knows.
fn unquote(value: &str) -> String {
    let value = value.trim();
    let inner = ['\'', '"']
        .into_iter()
        .find_map(|q| value.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(value);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{8}'),
            Some('s') => out.push(' '),
            Some(c @ ('\\' | '\'' | '"')) => out.push(c),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    /// An in-memory file system: path → text (a directory's text is its file names).
    fn read(files: &[(&str, &str)], start: &str) -> MyCnf {
        let map: HashMap<PathBuf, String> = files
            .iter()
            .map(|(p, t)| (PathBuf::from(p), (*t).to_owned()))
            .collect();
        parse_my_cnf(&|p| map.get(p).cloned(), Path::new(start))
    }

    #[test]
    fn client_section_gives_user_and_password() {
        let cnf = read(
            &[(
                "/h/.my.cnf",
                "[client]\nuser = alice\npassword=s3cret\nhost=db.example.com\nport=3307\nsocket=/run/mysqld/mysqld.sock\n",
            )],
            "/h/.my.cnf",
        );
        assert_eq!(cnf.user.as_deref(), Some("alice"));
        assert_eq!(cnf.password.as_deref(), Some("s3cret"));
        assert_eq!(cnf.host.as_deref(), Some("db.example.com"));
        assert_eq!(cnf.port, Some(3307));
        assert_eq!(cnf.socket.as_deref(), Some("/run/mysqld/mysqld.sock"));
        assert!(cnf.ignored.is_empty());
    }

    #[test]
    fn quoted_values_and_inline_comments() {
        let cnf = read(
            &[(
                "/c",
                "# a comment\n; another\n[client]\npassword = \"pa#ss word\"   # trailing\nuser='bob' # who\nsocket = /tmp/a\\sb.sock\nhost=h1 # c\n",
            )],
            "/c",
        );
        assert_eq!(cnf.password.as_deref(), Some("pa#ss word"));
        assert_eq!(cnf.user.as_deref(), Some("bob"));
        assert_eq!(cnf.socket.as_deref(), Some("/tmp/a b.sock"));
        assert_eq!(cnf.host.as_deref(), Some("h1"));
        // An unquoted # ends the value, as in the servers' own reader.
        let cnf = read(&[("/c", "[client]\npassword=ab#cd\n")], "/c");
        assert_eq!(cnf.password.as_deref(), Some("ab"));
        // Escapes inside quotes; a quote of the other kind is data.
        let cnf = read(&[("/c", "[client]\npassword=\"a\\\\b\\\"c'd\"\n")], "/c");
        assert_eq!(cnf.password.as_deref(), Some("a\\b\"c'd"));
    }

    #[test]
    fn later_sections_override_earlier() {
        let cnf = read(
            &[(
                "/c",
                "[client]\nuser=a\npassword=p1\n[mysqld]\nuser=server\n[mysql]\nuser=b\n[mariadb]\npassword=p2\n[client]\nhost=h\n",
            )],
            "/c",
        );
        // `[mysqld]` is not read; `[mysql]` beats `[client]`, `[mariadb]` beats both.
        assert_eq!(cnf.user.as_deref(), Some("b"));
        assert_eq!(cnf.password.as_deref(), Some("p2"));
        assert_eq!(cnf.host.as_deref(), Some("h"));
    }

    #[test]
    fn include_cycle_stops() {
        let cnf = read(
            &[
                ("/a", "[client]\nuser=a\n!include /b\n"),
                ("/b", "[client]\npassword=from-b\n!include /a\n"),
            ],
            "/a",
        );
        assert_eq!(cnf.user.as_deref(), Some("a"));
        assert_eq!(cnf.password.as_deref(), Some("from-b"));
        // The same file included twice, without a cycle, is read twice (the later value wins).
        let cnf = read(
            &[
                ("/a", "!include /c\n[client]\nuser=a\n!include /c\n"),
                ("/c", "[client]\nhost=c\n"),
            ],
            "/a",
        );
        assert_eq!(cnf.host.as_deref(), Some("c"));
    }

    #[test]
    fn include_depth_over_five_is_ignored() {
        // f0 includes f1 … f7; each sets its own user, so the last one read wins.
        let owned: Vec<(String, String)> = (0..8)
            .map(|i| {
                (
                    format!("/f{i}"),
                    format!("[client]\nuser=u{i}\n!include /f{}\n", i + 1),
                )
            })
            .collect();
        let files: Vec<(&str, &str)> = owned
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let cnf = read(&files, "/f0");
        assert_eq!(
            cnf.user.as_deref(),
            Some("u5"),
            "f0 plus five levels of includes"
        );
    }

    #[test]
    fn includedir_reads_cnf_files_in_name_order() {
        let cnf = read(
            &[
                ("/h/.my.cnf", "!includedir /h/conf.d\n"),
                ("/h/conf.d", "20-b.cnf\n10-a.cnf\nnotes.txt\n"),
                ("/h/conf.d/10-a.cnf", "[client]\nuser=a\nhost=first\n"),
                ("/h/conf.d/20-b.cnf", "[client]\nuser=b\n"),
                ("/h/conf.d/notes.txt", "[client]\nuser=never\n"),
            ],
            "/h/.my.cnf",
        );
        assert_eq!(cnf.user.as_deref(), Some("b"));
        assert_eq!(cnf.host.as_deref(), Some("first"));
        // A relative include is relative to the file that names it.
        let cnf = read(
            &[
                ("/h/.my.cnf", "!include extra.cnf\n"),
                ("/h/extra.cnf", "[client]\nuser=rel\n"),
            ],
            "/h/.my.cnf",
        );
        assert_eq!(cnf.user.as_deref(), Some("rel"));
    }

    #[test]
    fn unknown_options_are_listed_not_used() {
        let cnf = read(
            &[(
                "/c",
                "[client]\nssl_mode = VERIFY_IDENTITY\nssl-ca=/x.pem\nskip-ssl\nuser=u\nSSL_MODE=again\nport=notanumber\n[mysqld]\nmax_connections=5\n",
            )],
            "/c",
        );
        assert_eq!(cnf.user.as_deref(), Some("u"));
        assert_eq!(cnf.port, None);
        // Names only, dashes, once each; `[mysqld]` is not read at all; no value is listed.
        assert_eq!(cnf.ignored, ["ssl-mode", "ssl-ca", "skip-ssl", "port"]);
    }

    #[test]
    fn password_never_appears_in_debug_output() {
        let cnf = read(
            &[("/c", "[client]\nuser=u\npassword=hunter2\nssl-ca=hunter3\n")],
            "/c",
        );
        let shown = format!("{cnf:?} {:#?}", cnf);
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(
            !shown.contains("hunter3"),
            "an ignored option's value is never kept: {shown}"
        );
        assert!(shown.contains("<redacted>"), "{shown}");
        assert!(shown.contains("ssl-ca"), "{shown}");
    }

    proptest::proptest! {
        /// Option files are user data: whatever they hold, reading them must not panic, and a
        /// password never reaches the Debug text.
        #[test]
        fn arbitrary_text_never_panics_or_leaks(
            body in "(?s).{0,400}",
            secret in "[a-z0-9]{12}",
        ) {
            let text = format!("[client]\n{body}\npassword={secret}\n!include /x\n[mysql]\n{body}");
            let cnf = read(&[("/c", &text), ("/x", &body)], "/c");
            let shown = format!("{cnf:?}");
            proptest::prop_assert!(!shown.contains(&secret));
        }
    }

    #[test]
    fn a_missing_file_gives_nothing() {
        assert_eq!(read(&[], "/nope"), MyCnf::default());
    }
}
