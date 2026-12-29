//! The check on every write under `.saveslot/` (ADR-085): a committed file must not carry a
//! password, token or key. It errs towards refusing: the user is told which key, and can fix it.

use toml_edit::{DocumentMut, Item, TableLike, Value};

/// What was found, and where: a dotted key, or a line of a file that is not TOML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFound {
    pub key: String,
    pub what: &'static str,
}

const SECRET_WORDS: [&str; 9] = [
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "private_key",
    "credential",
];

/// A key or parameter of this name probably holds a secret: its value is not remembered, shown or
/// written to a file.
pub fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|w| name.contains(w))
}

/// The same for a parameter of a statement, whose name is the user's own and shorter: `:key`,
/// `:pin`. Not for the keys of SaveSlot's files, where `key` can be a setting.
pub fn is_secret_parameter(name: &str) -> bool {
    const WHOLE_WORDS: [&str; 6] = ["pass", "passphrase", "passcode", "pw", "pin", "auth"];
    const KEYS: [&str; 7] = [
        "accesskey",
        "aeskey",
        "authkey",
        "decryptionkey",
        "encryptionkey",
        "masterkey",
        "signingkey",
    ];
    let name = name.to_ascii_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    let joined: String = name.chars().filter(|c| c.is_alphanumeric()).collect();
    is_secret_name(&name)
        || joined == "key"
        || words.any(|w| WHOLE_WORDS.contains(&w))
        || KEYS.iter().any(|k| joined.ends_with(k))
}

/// Checks the text of the file `name` before it is written.
pub fn check_secrets(name: &str, text: &str) -> Result<(), SecretFound> {
    if name.ends_with(".toml")
        && let Ok(doc) = text.parse::<DocumentMut>()
    {
        walk_table(doc.as_table(), "")?;
    }
    // Comments and files that are not TOML.
    for (i, line) in text.lines().enumerate() {
        if let Some(what) = in_text(line) {
            return Err(SecretFound {
                key: format!("line {}", i + 1),
                what,
            });
        }
    }
    Ok(())
}

fn walk_table(table: &dyn TableLike, prefix: &str) -> Result<(), SecretFound> {
    for (key, item) in table.iter() {
        let path = if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        };
        // Under `[mapping]` the keys are file names.
        if prefix != "mapping" && is_secret_name(key) {
            return Err(SecretFound {
                key: path,
                what: "a password, secret or token",
            });
        }
        walk_item(item, &path)?;
    }
    Ok(())
}

fn walk_item(item: &Item, path: &str) -> Result<(), SecretFound> {
    match item {
        Item::None => Ok(()),
        Item::Value(v) => walk_value(v, path),
        Item::Table(t) => walk_table(t, path),
        Item::ArrayOfTables(all) => all.iter().try_for_each(|t| walk_table(t, path)),
    }
}

fn walk_value(v: &Value, path: &str) -> Result<(), SecretFound> {
    match v {
        Value::String(s) => match in_value(s.value()) {
            Some(what) => Err(SecretFound {
                key: path.to_string(),
                what,
            }),
            None => Ok(()),
        },
        Value::Array(a) => a.iter().try_for_each(|v| walk_value(v, path)),
        Value::InlineTable(t) => walk_table(t, path),
        _ => Ok(()),
    }
}

fn in_value(s: &str) -> Option<&'static str> {
    let conninfo = s.to_ascii_lowercase().contains("password=");
    in_text(s).or(conninfo.then_some("a password"))
}

/// Whether [`check_secrets`] would refuse a file for this value.
pub(crate) fn holds_secret(value: &str) -> bool {
    in_value(value).is_some()
}

/// A secret that can be told by its shape, wherever it stands.
fn in_text(s: &str) -> Option<&'static str> {
    if let Some(begin) = s.find("-----BEGIN ")
        && s.get(begin..)
            .is_some_and(|rest| rest.contains("PRIVATE KEY-----"))
    {
        return Some("a private key");
    }
    let access_key = s.match_indices("AKIA").any(|(at, _)| {
        let tail = s.get(at + 4..at + 20);
        tail.is_some_and(|t| {
            t.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
    });
    if access_key {
        return Some("a cloud access key");
    }
    url_with_secret(s)
}

fn url_with_secret(s: &str) -> Option<&'static str> {
    s.match_indices("://").find_map(|(at, sep)| {
        let rest = s.get(at + sep.len()..).unwrap_or_default();
        let url = rest
            .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>'))
            .next()
            .unwrap_or_default();
        let authority = url.split(['/', '?', '#']).next().unwrap_or_default();
        let userinfo = authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.split_once(':').is_some_and(|(_, p)| !p.is_empty()));
        if userinfo {
            return Some("a URL with a password");
        }
        let query = url.split_once('?')?.1.split('#').next()?;
        let mut given = query.split('&').filter_map(|p| p.split_once('='));
        given
            .any(|(name, value)| {
                let name = name.to_ascii_lowercase().replace('-', "_");
                // `{key}` and `$KEY` stand for one.
                let is_given = !value.is_empty() && !value.starts_with(['{', '$']);
                is_given && (is_secret_name(&name) || matches!(&*name, "key" | "subscription_key"))
            })
            .then_some("a URL with a password or key")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corpus_of_secrets_is_refused() {
        let toml = [
            "password = \"x\"",
            "[a.b]\nMyPasswd = 1",
            "[[data_source]]\nclient_secret = \"x\"",
            "x = { api_token = \"x\" }",
            "api_key = \"x\"",
            "private_key = \"x\"",
            "url = \"postgres://u:pw@host/db\"",
            "url = \"postgres://host/db?password=pw\"",
            "url = \"https://tiles.example/{z}/{x}/{y}.png?apikey=abc\"",
            "url = \"https://tiles.example/{z}/{x}/{y}.png?v=1&key=abc\"",
            "url = \"https://tiles.example/{z}?access_token=abc\"",
            "url = \"https://tiles.example/{z}?subscription-key=abc#x\"",
            "options = \"host=a password=b\"",
            "# postgres://u:pw@host",
            "k = \"AKIAABCDEFGHIJKLMNOP\"",
            "k = \"-----BEGIN RSA PRIVATE KEY-----\"",
        ];
        for text in toml {
            assert!(check_secrets("workspace.toml", text).is_err(), "{text}");
        }
        for text in ["see mysql://a:b@c", "-----BEGIN PRIVATE KEY-----"] {
            assert!(check_secrets("templates/t.sql", text).is_err(), "{text}");
        }
        let found = check_secrets("workspace.toml", "[[data_source]]\ntoken = 1").unwrap_err();
        assert_eq!(found.key, "data_source.token");
    }

    #[test]
    fn one_list_of_names_says_what_is_secret() {
        for name in [
            "passwd",
            "api_key",
            "credential",
            "private_key",
            "DB_Password",
            "my.pwd",
        ] {
            assert!(is_secret_name(name), "{name}");
            assert!(check_secrets("a.toml", &format!("{name} = 1")).is_err());
        }
        assert!(!is_secret_name("user_id"));
    }

    #[test]
    fn a_parameter_called_key_or_pin_holds_a_secret_and_a_primary_key_does_not() {
        for name in [
            "password",
            "key",
            "KEY",
            "pass",
            "db_pass",
            "pw",
            "pin",
            "auth",
            "passphrase",
            "access_key",
            "accessKey",
            "encryption-key",
            "aes_key",
        ] {
            assert!(is_secret_parameter(name), "{name}");
        }
        for name in [
            "customer_key",
            "primary_key",
            "keyword",
            "passenger_id",
            "compass",
            "author",
            "pinned",
        ] {
            assert!(!is_secret_parameter(name), "{name}");
        }
        // Keys of SaveSlot's own files are not judged by these.
        assert!(check_secrets("a.toml", "key = 1").is_ok());
    }

    #[test]
    fn ordinary_workspace_text_is_allowed() {
        let toml = [
            "[data_source.auth_source]\nkind = \"keychain\"",
            "auth = \"password\"",
            "[tls]\nclient_key = \"certs/client.key\"",
            "user = \"postgres\"",
            "url = \"postgres://user@host/db\"",
            "url = \"http://host:8080/a@b\"",
            "url = \"https://tiles.example/{z}?style=dark&key=\"",
            "url = \"https://tiles.example/{z}?key={key}&keyboard=1\"",
            "[mapping.\"reset_password.sql\"]\nschema = \"public\"",
            "note = \"AKIA is a prefix\"",
        ];
        for text in toml {
            assert_eq!(check_secrets("workspace.toml", text), Ok(()), "{text}");
        }
        let sql = "UPDATE users SET password = $1 WHERE token = $2;";
        assert_eq!(check_secrets("templates/t.sql", sql), Ok(()));
    }
}
