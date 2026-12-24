//! Static tables for completion: statement and clause keywords, and the built-in functions with
//! signatures worth showing. Model functions take precedence over a built-in of the same name.

use saveslot_sql::Dialect;

use crate::cursor::Clause;

pub(crate) fn statement_keywords(dialect: Dialect) -> &'static [&'static str] {
    const COMMON: &[&str] = &[
        "SELECT",
        "INSERT INTO",
        "UPDATE",
        "DELETE FROM",
        "WITH",
        "VALUES",
        "CREATE TABLE",
        "CREATE INDEX",
        "CREATE VIEW",
        "ALTER TABLE",
        "DROP TABLE",
        "TRUNCATE",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "SAVEPOINT",
        "SET",
        "SHOW",
        "EXPLAIN",
    ];
    const SQLITE: &[&str] = &[
        "SELECT",
        "INSERT INTO",
        "UPDATE",
        "DELETE FROM",
        "WITH",
        "VALUES",
        "CREATE TABLE",
        "CREATE INDEX",
        "CREATE VIEW",
        "ALTER TABLE",
        "DROP TABLE",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "SAVEPOINT",
        "PRAGMA",
        "ATTACH",
        "DETACH",
        "VACUUM",
        "EXPLAIN",
    ];
    if dialect == Dialect::Sqlite {
        SQLITE
    } else {
        COMMON
    }
}

const JOINS: &[&str] = &[
    "JOIN",
    "INNER JOIN",
    "LEFT JOIN",
    "LEFT OUTER JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "NATURAL JOIN",
];
const EXPRESSION_AFTER: &[&str] = &[
    "AND",
    "OR",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "NOT IN",
    "LIKE",
    "BETWEEN",
];
const EXPRESSION_START: &[&str] = &["CASE", "NOT", "NULL", "TRUE", "FALSE", "EXISTS"];

/// Keywords that fit where the caret is: after a complete operand the words that can follow it,
/// otherwise the words that can start the next operand.
pub(crate) fn clause_keywords(
    clause: Clause,
    after_operand: bool,
    dialect: Dialect,
) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if after_operand {
        let tail = [
            "WHERE",
            "GROUP BY",
            "HAVING",
            "ORDER BY",
            "LIMIT",
            "OFFSET",
            "UNION",
            "UNION ALL",
            "INTERSECT",
            "EXCEPT",
        ];
        match clause {
            Clause::Select => {
                out.extend(["AS", "FROM"]);
                out.extend(EXPRESSION_AFTER);
            }
            Clause::From => {
                out.push("AS");
                out.extend(JOINS);
                out.extend(tail);
            }
            Clause::Join => {
                out.extend(["AS", "ON", "USING"]);
                out.extend(JOINS);
                out.extend(tail);
            }
            Clause::On | Clause::Using => {
                out.extend(["AND", "OR"]);
                out.extend(JOINS);
                out.extend(tail);
            }
            Clause::Where => {
                out.extend(EXPRESSION_AFTER);
                out.extend(["GROUP BY", "HAVING", "ORDER BY", "LIMIT", "RETURNING"]);
            }
            Clause::GroupBy => out.extend(["HAVING", "ORDER BY", "LIMIT"]),
            Clause::Having => {
                out.extend(EXPRESSION_AFTER);
                out.extend(["ORDER BY", "LIMIT"]);
            }
            Clause::OrderBy => out.extend([
                "ASC",
                "DESC",
                "NULLS FIRST",
                "NULLS LAST",
                "LIMIT",
                "OFFSET",
            ]),
            Clause::Limit => out.push("OFFSET"),
            Clause::Set => {
                out.extend(EXPRESSION_AFTER);
                out.extend(["WHERE", "FROM", "RETURNING"]);
            }
            Clause::Values => out.extend(["ON CONFLICT", "RETURNING"]),
            Clause::InsertTarget => out.extend(["VALUES", "SELECT", "DEFAULT VALUES"]),
            Clause::UpdateTarget => out.extend(["SET", "AS"]),
            Clause::DeleteTarget => out.extend(["WHERE", "USING", "AS", "RETURNING"]),
            Clause::Conflict => out.extend(["DO NOTHING", "DO UPDATE SET"]),
            _ => {}
        }
    } else {
        match clause {
            Clause::Select => {
                out.extend(["DISTINCT", "ALL"]);
                out.extend(EXPRESSION_START);
            }
            Clause::From | Clause::Join => out.extend(["LATERAL", "ONLY"]),
            Clause::SetOp => out.extend(["SELECT", "ALL", "DISTINCT", "VALUES"]),
            Clause::On
            | Clause::Where
            | Clause::Having
            | Clause::GroupBy
            | Clause::OrderBy
            | Clause::Limit
            | Clause::Set
            | Clause::Returning => out.extend(EXPRESSION_START),
            _ => {}
        }
    }
    if dialect == Dialect::Sqlite {
        out.retain(|w| !w.starts_with("RIGHT") && !w.starts_with("FULL") && *w != "ILIKE");
    }
    out
}

/// Names whose calls make a select item an aggregate.
pub(crate) fn aggregate_names() -> &'static [&'static str] {
    &[
        "count",
        "sum",
        "avg",
        "min",
        "max",
        "array_agg",
        "string_agg",
        "bool_and",
        "bool_or",
        "every",
        "json_agg",
        "jsonb_agg",
        "json_object_agg",
        "jsonb_object_agg",
        "group_concat",
        "stddev",
        "variance",
        "stddev_pop",
        "stddev_samp",
        "var_pop",
        "var_samp",
        "xmlagg",
        "bit_and",
        "bit_or",
        "percentile_cont",
        "percentile_disc",
        "mode",
        "any_value",
    ]
}

/// (name, arguments as shown, result)
pub(crate) const BUILTINS: &[(&str, &str, &str)] = &[
    ("abs", "x numeric", "numeric"),
    ("array_agg", "expression", "array"),
    ("avg", "expression numeric", "numeric"),
    ("btrim", "string text, characters text", "text"),
    ("ceil", "x numeric", "numeric"),
    ("coalesce", "value, …", "same type"),
    ("concat", "value, …", "text"),
    ("concat_ws", "separator text, value, …", "text"),
    ("count", "expression", "bigint"),
    ("current_date", "", "date"),
    ("date_trunc", "field text, source timestamp", "timestamp"),
    ("dense_rank", "", "bigint"),
    ("extract", "field FROM source", "numeric"),
    ("floor", "x numeric", "numeric"),
    ("format", "template text, value, …", "text"),
    ("gen_random_uuid", "", "uuid"),
    ("greatest", "value, …", "same type"),
    ("group_concat", "expression, separator", "text"),
    ("ifnull", "value, fallback", "same type"),
    ("iif", "condition, then, else", "same type"),
    ("json_agg", "expression", "json"),
    ("jsonb_agg", "expression", "jsonb"),
    ("jsonb_build_object", "key, value, …", "jsonb"),
    ("lag", "value, offset integer, default", "same type"),
    ("lead", "value, offset integer, default", "same type"),
    ("least", "value, …", "same type"),
    ("left", "string text, n integer", "text"),
    ("length", "string text", "integer"),
    ("lower", "string text", "text"),
    ("lpad", "string text, length integer, fill text", "text"),
    ("ltrim", "string text, characters text", "text"),
    ("max", "expression", "same type"),
    ("md5", "string text", "text"),
    ("min", "expression", "same type"),
    ("now", "", "timestamptz"),
    ("nullif", "value1, value2", "same type"),
    ("position", "substring IN string", "integer"),
    ("power", "a numeric, b numeric", "numeric"),
    ("rank", "", "bigint"),
    (
        "regexp_replace",
        "source text, pattern text, replacement text, flags text",
        "text",
    ),
    ("replace", "string text, from text, to text", "text"),
    ("right", "string text, n integer", "text"),
    ("round", "x numeric, digits integer", "numeric"),
    ("row_number", "", "bigint"),
    ("rpad", "string text, length integer, fill text", "text"),
    ("rtrim", "string text, characters text", "text"),
    (
        "split_part",
        "string text, delimiter text, n integer",
        "text",
    ),
    ("strftime", "format text, time, modifier, …", "text"),
    ("string_agg", "expression text, delimiter text", "text"),
    (
        "substr",
        "string text, start integer, length integer",
        "text",
    ),
    (
        "substring",
        "string text, start integer, length integer",
        "text",
    ),
    ("sum", "expression numeric", "numeric"),
    ("to_char", "value, format text", "text"),
    ("to_timestamp", "double precision", "timestamptz"),
    ("trim", "string text", "text"),
    ("typeof", "value", "text"),
    ("upper", "string text", "text"),
];

/// What may follow the column list of `CREATE TABLE` on MySQL and MariaDB.
pub(crate) fn mysql_table_options(mariadb: bool) -> &'static [&'static str] {
    if mariadb {
        &[
            "ENGINE",
            "AUTO_INCREMENT",
            "DEFAULT CHARSET",
            "CHARACTER SET",
            "COLLATE",
            "COMMENT",
            "ROW_FORMAT",
            "PAGE_CHECKSUM",
            "TRANSACTIONAL",
            "KEY_BLOCK_SIZE",
            "PARTITION BY",
            "AS SELECT",
        ]
    } else {
        &[
            "ENGINE",
            "AUTO_INCREMENT",
            "DEFAULT CHARSET",
            "CHARACTER SET",
            "COLLATE",
            "COMMENT",
            "ROW_FORMAT",
            "ENCRYPTION",
            "KEY_BLOCK_SIZE",
            "TABLESPACE",
            "PARTITION BY",
            "AS SELECT",
        ]
    }
}
