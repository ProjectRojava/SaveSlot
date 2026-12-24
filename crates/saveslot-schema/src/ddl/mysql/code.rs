//! Views, routines, triggers and events: the server's own `SHOW CREATE` text, named by schema.

use saveslot_core::sql::{TokenKind, tokenize_dialect};
use saveslot_lang::{SqlDialect, sql_dialect};
use saveslot_model::{Body, Object, ObjectKey, ObjectKind, ViewBody};

use super::{DdlError, Generator};

impl Generator<'_> {
    fn dialect(&self) -> SqlDialect {
        sql_dialect(self.w.engine)
    }

    /// `text` with the name after `noun` qualified by `schema`, unless it is already.
    /// For a trigger, the table after `ON` is qualified too: it must be in the trigger's schema.
    fn qualified_source(&self, text: &str, noun: &str, schema: &str) -> Result<String, DdlError> {
        let quote = |s: &str| self.w.quote(s);
        let tokens = tokenize_dialect(text, self.dialect(), None);
        let code: Vec<usize> = (0..tokens.len())
            .filter(|&i| !tokens[i].kind.is_trivia())
            .collect();
        let word = |i: usize, w: &str| {
            tokens[i].kind == TokenKind::Word
                && text[tokens[i].range.clone()].eq_ignore_ascii_case(w)
        };
        // `DEFINER=view@host` is no `VIEW`: a word after `=` is a value.
        let after_equals = |at: usize| {
            at > 0
                && tokens[code[at - 1]].kind == TokenKind::Operator
                && &text[tokens[code[at - 1]].range.clone()] == "="
        };
        let named = |from: usize| -> Option<usize> {
            let mut at = from;
            // `IF NOT EXISTS` sits between the noun and the name.
            if word(*code.get(at)?, "if") {
                at += 3;
            }
            let t = *code.get(at)?;
            matches!(tokens[t].kind, TokenKind::Word | TokenKind::QuotedIdent).then_some(at)
        };
        let dotted = |at: usize| {
            code.get(at + 1).is_some_and(|&n| {
                tokens[n].kind == TokenKind::Punct && &text[tokens[n].range.clone()] == "."
            })
        };
        let mut inserts: Vec<(usize, String)> = Vec::new();
        if let Some(n) = (0..code.len()).find(|&n| word(code[n], noun) && !after_equals(n)) {
            if let Some(at) = named(n + 1).filter(|&at| !dotted(at)) {
                inserts.push((tokens[code[at]].range.start, format!("{}.", quote(schema)?)));
            }
            if noun.eq_ignore_ascii_case("trigger")
                && let Some(on) = (n + 1..code.len()).find(|&k| word(code[k], "on"))
                && let Some(at) = named(on + 1).filter(|&at| !dotted(at))
            {
                inserts.push((tokens[code[at]].range.start, format!("{}.", quote(schema)?)));
            }
        }
        let mut out = text.to_owned();
        inserts.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (at, prefix) in inserts {
            out.insert_str(at, &prefix);
        }
        Ok(out)
    }

    pub(super) fn create_view(&mut self, key: &ObjectKey, v: &ViewBody) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let Some(definition) = v.definition.as_deref().map(str::trim) else {
            return Err(Self::unsupported(&name, "the view's text was not read"));
        };
        let replace = self.replaced.contains(key);
        let full = definition
            .get(..7)
            .is_some_and(|h| h.eq_ignore_ascii_case("create "));
        let sql = if full {
            let text = self.qualified_source(definition, "view", &key.schema)?;
            if replace { or_replace(&text) } else { text }
        } else {
            // A view made in a form or read from a file: only the query is known.
            let or_replace = if replace { "OR REPLACE " } else { "" };
            let body = definition.trim_end_matches(';').trim_end();
            let mut sql = format!("CREATE {or_replace}VIEW {qualified} AS {body}");
            if let Some(option) = &v.check_option {
                sql.push_str(&format!(
                    " WITH {} CHECK OPTION",
                    option.to_ascii_uppercase()
                ));
            }
            sql
        };
        self.raw(&sql, &name);
        Ok(())
    }

    pub(super) fn create_code(&mut self, key: &ObjectKey, o: &Object) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let Some(source) = o.source() else {
            return Err(Self::unsupported(&name, "its definition was not read"));
        };
        let noun = match (&o.body, key.kind) {
            (Body::Routine(_), ObjectKind::Function) => "function",
            (Body::Routine(_), ObjectKind::Procedure) => "procedure",
            (Body::Trigger(_), _) => "trigger",
            (Body::Event(_), _) => "event",
            _ => return Err(Self::unsupported(&name, "it is not code")),
        };
        let sql = self.qualified_source(source, noun, &key.schema)?;
        self.raw(&sql, &name);
        Ok(())
    }
}

/// `CREATE VIEW` made to replace what is there.
fn or_replace(text: &str) -> String {
    match text.get(..7) {
        Some(head) if head.eq_ignore_ascii_case("create ") => {
            let rest = &text[7..];
            if rest
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("or replace")
            {
                text.to_owned()
            } else {
                format!("CREATE OR REPLACE {rest}")
            }
        }
        _ => text.to_owned(),
    }
}
