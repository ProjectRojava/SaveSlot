//! Visibility patterns (CN-13): which databases and schemas of a data source SaveSlot shows and
//! introspects. Glob lists, `*` and `?` only, matched case-insensitively on whole names.

use serde::{Deserialize, Serialize};

/// Include/exclude glob lists. An empty include list admits every name; an exclude match always
/// wins, so an excluded schema is never introspected.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternList {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl PatternList {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    pub fn allows(&self, name: &str) -> bool {
        if self.exclude.iter().any(|p| glob_match(p, name)) {
            return false;
        }
        self.include.is_empty() || self.include.iter().any(|p| glob_match(p, name))
    }
}

/// Per data source: patterns for databases and for schemas.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visibility {
    #[serde(default)]
    pub databases: PatternList,
    #[serde(default)]
    pub schemas: PatternList,
}

impl Visibility {
    pub fn is_default(&self) -> bool {
        self.databases.is_empty() && self.schemas.is_empty()
    }
}

/// `*` matches any run of characters (also empty), `?` exactly one; everything else literally,
/// ignoring case. Works on `char`s, so it never splits a UTF-8 sequence.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let n: Vec<char> = name.chars().flat_map(char::to_lowercase).collect();
    // Iterative matching with one backtrack point (the last `*`): linear in practice, no recursion.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ni));
                pi += 1;
            }
            Some(c) if *c == '?' || *c == n[ni] => {
                pi += 1;
                ni += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    pi = sp + 1;
                    ni = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_whole_names_case_insensitively() {
        assert!(glob_match("pg_*", "PG_catalog"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "ac"));
        assert!(!glob_match("pg_", "pg_catalog"));
        assert!(glob_match("*_tmp", "x_tmp"));
        assert!(!glob_match("*_tmp", "x_tmp2"));
        assert!(glob_match("é*", "Éclair"));
        assert!(glob_match("a*b*c", "aXXbYYc"));
        assert!(!glob_match("a*b*c", "aXXbYY"));
    }

    #[test]
    fn exclude_wins_and_an_empty_include_admits_everything() {
        let p = PatternList {
            include: vec![],
            exclude: vec!["tmp_*".into()],
        };
        assert!(p.allows("public") && !p.allows("tmp_1"));
        let p = PatternList {
            include: vec!["app*".into(), "tmp_keep".into()],
            exclude: vec!["tmp_*".into()],
        };
        assert!(p.allows("app_eu"));
        assert!(!p.allows("tmp_keep"), "an exclude beats an include");
        assert!(!p.allows("other"));
    }
}
