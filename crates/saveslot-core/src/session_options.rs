//! Per-profile session options: timeouts, extra `SET`s, a startup script and keep-alive.
//! Applied by the driver after its own session setup (design §6.5), in this order: timeouts,
//! `application_name`, extra `SET`s, startup script.

use serde::{Deserialize, Serialize};

use crate::edit::quote_literal;
use crate::error::CoreError;

/// One `SET key = 'value'`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetOption {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionOptions {
    /// Seconds; `None` leaves the server (or the global setting) alone, `Some(0)` turns it off.
    pub statement_timeout_secs: Option<u64>,
    pub lock_timeout_secs: Option<u64>,
    pub idle_in_transaction_timeout_secs: Option<u64>,
    /// Appended to `SaveSlot` in `application_name` (what `pg_stat_activity` shows).
    pub app_name_suffix: String,
    pub extra_sets: Vec<SetOption>,
    /// SQL run once per new session after the `SET`s. A failure fails the connection.
    pub startup_script: String,
    /// Run `SELECT 1` this often while a session is idle; 0 = never.
    pub keepalive_secs: u64,
}

fn valid_key(k: &str) -> bool {
    let mut chars = k.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && k.len() <= 64
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

impl SessionOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        for s in &self.extra_sets {
            if !valid_key(&s.key) {
                return Err(CoreError::Invalid(format!(
                    "`{}` is not a valid setting name (letters, digits, `_` and `.`)",
                    s.key
                )));
            }
        }
        Ok(())
    }

    /// `application_name` for new sessions: `SaveSlot` or `SaveSlot - <suffix>` (control characters
    /// removed, at most 63 bytes as PostgreSQL truncates there anyway).
    pub fn application_name(&self) -> String {
        let suffix: String = self
            .app_name_suffix
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let suffix = suffix.trim();
        let mut name = if suffix.is_empty() {
            "SaveSlot".to_owned()
        } else {
            format!("SaveSlot - {suffix}")
        };
        while name.len() > 63 {
            name.pop();
        }
        name
    }

    /// The `SET` statements to run, in order. Values are always quoted literals.
    pub fn set_statements(&self) -> Vec<String> {
        let mut out = Vec::new();
        let ms = |name: &str, v: Option<u64>, out: &mut Vec<String>| {
            if let Some(s) = v {
                out.push(format!("SET {name} = {}", s.saturating_mul(1_000)));
            }
        };
        ms("statement_timeout", self.statement_timeout_secs, &mut out);
        ms("lock_timeout", self.lock_timeout_secs, &mut out);
        ms(
            "idle_in_transaction_session_timeout",
            self.idle_in_transaction_timeout_secs,
            &mut out,
        );
        if !self.app_name_suffix.trim().is_empty() {
            out.push(format!(
                "SET application_name = {}",
                quote_literal(&self.application_name())
            ));
        }
        for s in &self.extra_sets {
            out.push(format!("SET {} = {}", s.key, quote_literal(&s.value)));
        }
        out
    }
}

/// Parse the form's "extra settings" text: one `key = value` per line; blank lines and `#` comments
/// are ignored.
pub fn parse_extra_sets(text: &str) -> Result<Vec<SetOption>, CoreError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(CoreError::Invalid(format!(
                "line {}: expected `name = value`",
                i + 1
            )));
        };
        let (k, v) = (k.trim(), v.trim().trim_matches('\'').to_owned());
        if !valid_key(k) {
            return Err(CoreError::Invalid(format!(
                "line {}: `{k}` is not a valid setting name",
                i + 1
            )));
        }
        out.push(SetOption {
            key: k.to_owned(),
            value: v,
        });
    }
    Ok(out)
}

pub fn format_extra_sets(sets: &[SetOption]) -> String {
    sets.iter()
        .map(|s| format!("{} = {}", s.key, s.value))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_come_in_a_fixed_order_with_quoted_values() {
        let o = SessionOptions {
            statement_timeout_secs: Some(30),
            lock_timeout_secs: Some(0),
            idle_in_transaction_timeout_secs: Some(300),
            app_name_suffix: "prod \u{7} reports".into(),
            extra_sets: vec![
                SetOption {
                    key: "search_path".into(),
                    value: "app, public".into(),
                },
                SetOption {
                    key: "my.setting".into(),
                    value: "it's".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            o.set_statements(),
            [
                "SET statement_timeout = 30000",
                "SET lock_timeout = 0",
                "SET idle_in_transaction_session_timeout = 300000",
                "SET application_name = 'SaveSlot - prod  reports'",
                "SET search_path = 'app, public'",
                "SET my.setting = 'it''s'",
            ]
        );
        assert!(SessionOptions::default().set_statements().is_empty());
        assert_eq!(SessionOptions::default().application_name(), "SaveSlot");
    }

    #[test]
    fn names_that_could_inject_sql_are_rejected() {
        for bad in ["a b", "x; drop table t", "1abc", "a-b", "", "é"] {
            let o = SessionOptions {
                extra_sets: vec![SetOption {
                    key: bad.into(),
                    value: "v".into(),
                }],
                ..Default::default()
            };
            assert!(o.validate().is_err(), "{bad}");
            assert!(parse_extra_sets(&format!("{bad} = v")).is_err(), "{bad}");
        }
        assert!(
            SessionOptions {
                keepalive_secs: 30,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn the_settings_text_round_trips() {
        let text = "# comment\n\nsearch_path = app, public\nstatement_timeout='5s'\n";
        let sets = parse_extra_sets(text).unwrap();
        assert_eq!(sets.len(), 2);
        assert_eq!(
            sets[1].value, "5s",
            "surrounding quotes are dropped, they are added when run"
        );
        assert_eq!(parse_extra_sets(&format_extra_sets(&sets)).unwrap(), sets);
        assert!(parse_extra_sets("no equals sign").is_err());
    }

    #[test]
    fn a_long_suffix_is_cut_to_63_bytes() {
        let o = SessionOptions {
            app_name_suffix: "x".repeat(100),
            ..Default::default()
        };
        assert_eq!(o.application_name().len(), 63);
    }
}
