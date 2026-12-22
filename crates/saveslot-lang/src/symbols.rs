//! What a SQL file declares and mentions, for the workspace index: statements, `WITH` names, the
//! objects it creates and the ones it reads or writes. No model: names are as written.

use saveslot_sql::ast::{AstNode, TableRef, TargetRef, ident_text};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode, SyntaxToken, parse};
use serde::{Deserialize, Serialize};

use crate::editing::{is_statement, statement_span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SymbolKind {
    Statement,
    Cte,
    Created,
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub kind: SymbolKind,
    /// Without quotes, `schema.name` where the text qualifies it. A statement's first words.
    pub name: String,
    /// Byte offset in the text.
    pub offset: usize,
    /// Counted from 1.
    pub line: u32,
}

/// Every symbol of `text`, in the order it appears.
pub fn symbols(text: &str, dialect: Dialect) -> Vec<Symbol> {
    let newlines: Vec<usize> = text.match_indices('\n').map(|(i, _)| i).collect();
    let line = |offset: usize| {
        u32::try_from(newlines.partition_point(|&n| n < offset) + 1).unwrap_or(u32::MAX)
    };
    let mut out = Vec::new();
    let mut push = |kind, name: String, offset: usize| {
        if !name.is_empty() {
            out.push(Symbol {
                kind,
                name,
                offset,
                line: line(offset),
            });
        }
    };
    let root = parse(text, dialect).syntax();
    for statement in root.children().filter(|n| is_statement(n.kind())) {
        if matches!(
            statement.kind(),
            SyntaxKind::META_STMT | SyntaxKind::DELIMITER_STMT
        ) {
            continue;
        }
        push(
            SymbolKind::Statement,
            label(&statement),
            statement_span(text, &statement).start,
        );
        let ctes: Vec<SyntaxToken> = statement
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::CTE)
            .filter_map(|n| first_word(&n))
            .collect();
        for name in &ctes {
            push(SymbolKind::Cte, ident_text(name), start(name));
        }
        // The first target of a `CREATE` is what it creates; `CREATE INDEX … ON t` reads `t`.
        let mut created = false;
        for node in statement.descendants() {
            let (kind, parts) = if let Some(target) = TargetRef::cast(node.clone()) {
                let creates = !created
                    && node
                        .parent()
                        .is_some_and(|p| p.kind() == SyntaxKind::CREATE_STMT);
                created |= creates;
                let kind = if creates {
                    SymbolKind::Created
                } else {
                    SymbolKind::Referenced
                };
                (kind, target.parts())
            } else if let Some(table) = TableRef::cast(node) {
                let parts = table.name_parts();
                if let [only] = parts.as_slice()
                    && ctes
                        .iter()
                        .any(|c| ident_text(c).eq_ignore_ascii_case(&ident_text(only)))
                {
                    continue;
                }
                (SymbolKind::Referenced, parts)
            } else {
                continue;
            };
            if let Some(first) = parts.first() {
                let name: Vec<String> = parts.iter().map(ident_text).collect();
                push(kind, name.join("."), start(first));
            }
        }
    }
    out.sort_by_key(|s| s.offset);
    out
}

/// The statement's first words, for the list. It is cached on disk, so literals are left out and
/// it stops before anything that names a password.
fn label(statement: &SyntaxNode) -> String {
    let mut words = Vec::new();
    for token in statement
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia())
        .take(6)
    {
        let secret = ["password", "identified", "secret", "token"]
            .iter()
            .any(|w| token.text().eq_ignore_ascii_case(w));
        if secret {
            words.push("…".to_owned());
            break;
        }
        words.push(match token.kind() {
            SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING => "…".to_owned(),
            _ => token.text().to_owned(),
        });
    }
    let label = words.join(" ");
    let mut cut: String = label.chars().take(48).collect();
    if cut.len() < label.len() {
        cut.push('…');
    }
    cut
}

fn first_word(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| !t.kind().is_trivia())
}

fn start(token: &SyntaxToken) -> usize {
    token.text_range().start().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use SymbolKind::*;
    use saveslot_sql::MySqlSyntax;

    fn found(text: &str, dialect: Dialect) -> Vec<(SymbolKind, String, u32)> {
        symbols(text, dialect)
            .into_iter()
            .filter(|s| s.kind != Statement)
            .map(|s| (s.kind, s.name, s.line))
            .collect()
    }

    fn want(list: &[(SymbolKind, &str, u32)]) -> Vec<(SymbolKind, String, u32)> {
        list.iter()
            .map(|(k, n, l)| (*k, (*n).to_owned(), *l))
            .collect()
    }

    #[test]
    fn symbols_are_found_in_every_dialect() {
        let mysql = Dialect::MySql(MySqlSyntax::default());
        for (dialect, open, close) in [
            (Dialect::Postgres, '"', '"'),
            (Dialect::CockroachDb, '"', '"'),
            (Dialect::Sqlite, '[', ']'),
            (mysql, '`', '`'),
        ] {
            let text = format!(
                "CREATE TABLE {open}Big Orders{close} (id int);\n\
                 CREATE VIEW app.recent AS SELECT * FROM app.orders;\n\
                 WITH paid AS (SELECT * FROM payments)\n\
                 SELECT * FROM paid JOIN {open}Users{close} u ON true;\n\
                 UPDATE stock SET n = 1;\n"
            );
            assert_eq!(
                found(&text, dialect),
                want(&[
                    (Created, "Big Orders", 1),
                    (Created, "app.recent", 2),
                    (Referenced, "app.orders", 2),
                    (Cte, "paid", 3),
                    (Referenced, "payments", 3),
                    (Referenced, "Users", 4),
                    (Referenced, "stock", 5),
                ]),
                "{dialect:?}"
            );
        }
        let script = "DELIMITER $$\nCREATE PROCEDURE tidy() BEGIN DELETE FROM logs; END$$\n\
                      DELIMITER ;\nSELECT * FROM audit;\n";
        let names: Vec<String> = found(script, mysql).into_iter().map(|s| s.1).collect();
        assert!(names.contains(&"tidy".to_owned()), "{names:?}");
        assert!(names.contains(&"audit".to_owned()), "{names:?}");
    }

    #[test]
    fn every_statement_is_a_symbol_with_its_place() {
        let text = "-- first\nSELECT 1;\n\nDELETE FROM t;";
        let statements: Vec<(String, u32)> = symbols(text, Dialect::Postgres)
            .into_iter()
            .filter(|s| s.kind == Statement)
            .map(|s| {
                assert!(text[s.offset..].starts_with(&s.name[..6]), "{s:?}");
                (s.name, s.line)
            })
            .collect();
        assert_eq!(
            statements,
            [("SELECT 1".to_owned(), 2), ("DELETE FROM t".to_owned(), 4)]
        );
    }

    #[test]
    fn a_statement_label_holds_no_literal_or_password() {
        for text in [
            "CREATE USER u PASSWORD 'hunter2';",
            "INSERT INTO k VALUES ('hunter2');",
            "SELECT $$hunter2$$;",
            "CREATE USER u IDENTIFIED BY \"hunter2\";",
        ] {
            for symbol in symbols(text, Dialect::Postgres) {
                assert!(!symbol.name.contains("hunter2"), "{symbol:?}");
            }
        }
    }

    #[test]
    fn broken_sql_still_yields_what_parsed() {
        let names: Vec<String> = found(
            "CREATE TABLE ok (id int);\nSELECT * FROM (( WHERE ;\nSELECT * FROM other",
            Dialect::Postgres,
        )
        .into_iter()
        .map(|s| s.1)
        .collect();
        assert_eq!(names, ["ok", "other"]);
    }
}
