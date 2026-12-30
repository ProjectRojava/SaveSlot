//! Looks for secrets before an archive is written. It errs towards finding one: the user is told
//! where it is, and can take it out or leave its section out.

use super::{Archive, Section};
use crate::external_tool::secret_argument;
use crate::sql::{Token, TokenKind, tokenize_dialect};
use crate::workspace::{check_secrets, is_secret_name};
use crate::{
    AuthSource, ConnectionProfile, EngineKind, OPT_MYSQL_ALLOW_RSA_EXCHANGE, SavedProfile,
};

/// Something that looks like a secret: where it is and what it looks like, never the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub section: Section,
    pub item: String,
    pub what: &'static str,
}

const PASSWORD: &str = "a password, secret or token";

/// What names the item, unless the name is what must not be shown.
fn title(name: &str, instead: &str, index: usize) -> String {
    if check_secrets("", name).is_ok() && !name.to_ascii_lowercase().contains("password=") {
        name.to_string()
    } else {
        format!("{instead} {}", index + 1)
    }
}

impl Archive {
    /// The first thing in it that looks like a secret.
    pub fn check(&self) -> Result<(), Found> {
        for (key, value) in &self.settings {
            let mut table = toml::Table::new();
            let last = key.rsplit('.').next().unwrap_or(key);
            table.insert(last.to_string(), value.clone());
            check_secrets("settings.toml", &table.to_string()).map_err(|found| Found {
                section: Section::Settings,
                item: key.clone(),
                what: found.what,
            })?;
        }
        // Names do not count in these: a command or a colour can be called `token`.
        for (i, (file, text)) in self.files.iter().enumerate() {
            let item = title(file.path(), "File", i);
            check_secrets("", text).map_err(|found| Found {
                section: file.section(),
                item: format!("{item}, {}", found.key),
                what: found.what,
            })?;
        }
        for (i, tool) in self.tools.iter().enumerate() {
            if let Some(argument) = secret_argument(&tool.arguments) {
                let tool = title(&tool.name, "Tool", i);
                return Err(Found {
                    section: Section::Tools,
                    item: format!("{tool}, argument {}", argument + 1),
                    what: PASSWORD,
                });
            }
        }
        for (i, p) in self.connections.iter().enumerate() {
            check_connection(p).map_err(|(place, what)| Found {
                section: Section::DataSources,
                item: format!("{}, {place}", title(&p.name, "Data source", i)),
                what,
            })?;
        }
        // Everything again as it will be written, whatever became of it above.
        for section in Section::ALL {
            check_secrets("", &self.only(section).to_text()).map_err(|found| Found {
                section,
                item: found.key,
                what: found.what,
            })?;
        }
        Ok(())
    }
}

fn check_connection(p: &ConnectionProfile) -> Result<(), (String, &'static str)> {
    let mut named = p.clone();
    // The name of an option, not of a password.
    named.options.remove(OPT_MYSQL_ALLOW_RSA_EXCHANGE);
    let text = toml::to_string(&SavedProfile(&named)).unwrap_or_default();
    check_secrets("connection.toml", &text).map_err(|found| (found.key, found.what))?;
    let mut options = named.options.iter();
    if let Some((key, _)) = options.find(|(_, value)| gives_secret(value)) {
        return Err((format!("options.{key}"), PASSWORD));
    }
    let sets = &p.session.extra_sets;
    if let Some(i) = sets
        .iter()
        .position(|s| (is_secret_name(&s.key) && !s.value.is_empty()) || gives_secret(&s.value))
    {
        return Err((format!("SET line {}", i + 1), PASSWORD));
    }
    if let AuthSource::Command { args, .. } = &p.auth_source
        && secret_argument(args).is_some()
    {
        return Err(("the password command".into(), PASSWORD));
    }
    if sets_password(&p.session.startup_script, p.engine) {
        return Err(("startup script".into(), "a password"));
    }
    Ok(())
}

/// Whether `text` has something like `app.token=x` or `password = x` in it.
fn gives_secret(text: &str) -> bool {
    text.match_indices('=').any(|(at, _)| {
        let before = text.get(..at).unwrap_or_default().trim_end();
        let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-');
        let name = before.rsplit(|c| !is_part(c)).next().unwrap_or_default();
        let after = text.get(at + 1..).unwrap_or_default().trim_start();
        let value = after.trim_start_matches(['\'', '"']);
        let word = value.split(|c| !is_part(c)).next().unwrap_or_default();
        let is_switch = ["true", "false", "on", "off", "null"]
            .iter()
            .any(|s| word.eq_ignore_ascii_case(s));
        is_secret_name(name) && !name.ends_with("_encryption") && !word.is_empty() && !is_switch
    })
}

/// Whether `script` gives anything a password or token: `PASSWORD 'x'`, `IDENTIFIED BY 'x'`,
/// `SET app.token = 'x'`.
fn sets_password(script: &str, engine: EngineKind) -> bool {
    let dialect = match engine {
        EngineKind::MySql | EngineKind::MariaDb => {
            saveslot_sql::Dialect::MySql(saveslot_sql::MySqlSyntax::default())
        }
        EngineKind::Sqlite => saveslot_sql::Dialect::Sqlite,
        EngineKind::Postgres | EngineKind::Cockroach | EngineKind::DuckDb => {
            saveslot_sql::Dialect::Postgres
        }
    };
    let text = |t: &Token| script.get(t.range.clone()).unwrap_or_default();
    let tokens: Vec<Token> = tokenize_dialect(script, dialect, None)
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .collect();
    let is_text = |t: &Token| {
        matches!(
            t.kind,
            TokenKind::String | TokenKind::DollarString | TokenKind::QuotedIdent
        ) && text(t).chars().any(char::is_alphanumeric)
    };
    tokens
        .split(|t| t.kind == TokenKind::Semicolon)
        .any(|statement| {
            let in_body = statement.iter().any(|t| {
                // The body of a `DO` block or function is SQL again.
                t.kind == TokenKind::DollarString
                    && body(text(t)).is_some_and(|inner| sets_password(inner, engine))
                    // `dblink_connect('host=a password=x')`
                    || t.kind == TokenKind::String && gives_secret(text(t))
            });
            in_body
                || statement.iter().enumerate().any(|(i, t)| {
                    let after = statement.get(i + 1..).unwrap_or_default();
                    let name = text(t).trim_matches(['"', '`', '\'']);
                    if name.eq_ignore_ascii_case("identified") {
                        return after.iter().any(is_text);
                    }
                    if !is_secret_name(name) {
                        return false;
                    }
                    // `PASSWORD 'x'`, `= 'x'`, `TO 'x'`, `('x')`, and `FOR 'a'@'b' = 'x'`.
                    let after = match after.iter().position(|t| matches!(text(t), "=" | ":=")) {
                        Some(at) => after.get(at..).unwrap_or_default(),
                        None => after,
                    };
                    let link = |t: &&Token| {
                        let t = text(t);
                        matches!(t, "=" | ":=" | "(" | ",") || t.eq_ignore_ascii_case("to")
                    };
                    after.iter().find(|t| !link(t)).is_some_and(is_text)
                })
        })
}

/// What is between the `$tag$`s.
fn body(dollar: &str) -> Option<&str> {
    let tag = dollar.get(..dollar.get(1..)?.find('$')? + 2)?;
    dollar.strip_prefix(tag)?.strip_suffix(tag)
}
