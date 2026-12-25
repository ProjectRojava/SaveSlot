//! A cheap change detector for one schema (ADR-019): equal values mean nothing the explorer
//! shows has changed, so a stored model can be kept.
//!
//! The server hashes the schema's catalog rows itself and sends back one row, so a schema of any
//! size costs a single round trip. The contract is *no false negatives*: whatever the model reads
//! must be in the hash. `information_schema.tables.update_time` is not a safe signal: InnoDB moves
//! it with every `INSERT`, and where it is NULL a column change leaves it NULL, so the hash covers
//! the definitions themselves. What data does (row counts, the auto-increment counter, index
//! cardinality, update times) is left out on purpose: an insert must not force a re-read.

use saveslot_core::{CatalogShape, MySqlFlavor};

use crate::connect::Connection;
use crate::error::MySqlError;
use crate::exec::Outcome;
use crate::introspect::catalog_shape;

/// One value as unambiguous text: its length first, so `('ab', 'c')` and `('a', 'bc')` differ,
/// and a NULL differs from an empty string.
fn value(column: &str) -> String {
    format!(
        "IFNULL(CONCAT(CHAR_LENGTH(CONVERT({column} USING utf8mb4)), ':', CONVERT({column} USING utf8mb4)), '-')"
    )
}

/// `rows:hash` of the catalog rows of `from` that satisfy `filter`, where `hash` is the XOR of a
/// 64-bit digest of each row's `columns`. Rows of a catalog table are unique, so the XOR does not
/// cancel; the count guards against two changes that happen to. `SHA2` because newer MySQL 9
/// releases no longer have `MD5` and `SHA1` built in.
fn part(from: &str, filter: &str, columns: &[&str]) -> String {
    let row = columns
        .iter()
        .map(|c| value(c))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "(SELECT CONCAT(COUNT(*), ':', COALESCE(BIT_XOR(h), 0)) FROM \
         (SELECT CAST(CONV(SUBSTRING(SHA2(CONCAT_WS('|', {row}), 256), 1, 16), 16, 10) AS UNSIGNED) AS h \
          FROM information_schema.{from} WHERE {filter}) q)"
    )
}

/// The statement for a server with this catalog `shape`. The schema is bound as `$1` wherever it
/// is used.
fn statement(flavor: MySqlFlavor, shape: CatalogShape) -> String {
    let mut parts = vec![
        part(
            "tables",
            "table_schema = $1",
            &[
                "table_name",
                "table_type",
                "engine",
                "row_format",
                "table_collation",
                "table_comment",
                "create_options",
            ],
        ),
        part(
            "columns",
            "table_schema = $1",
            &[
                "table_name",
                "column_name",
                "ordinal_position",
                "column_default",
                "is_nullable",
                "data_type",
                "column_type",
                "character_set_name",
                "collation_name",
                "column_key",
                "extra",
                "column_comment",
                "generation_expression",
            ],
        ),
    ];
    let mut index = vec![
        "table_name",
        "index_name",
        "non_unique",
        "seq_in_index",
        "column_name",
        "collation",
        "sub_part",
        "index_type",
        "index_comment",
    ];
    if shape.index_expressions {
        index.push("expression");
    }
    parts.push(part("statistics", "table_schema = $1", &index));
    let mut constraint = vec!["table_name", "constraint_name", "constraint_type"];
    if shape.enforced {
        constraint.push("enforced");
    }
    parts.push(part("table_constraints", "table_schema = $1", &constraint));
    parts.push(part(
        "key_column_usage",
        "table_schema = $1",
        &[
            "table_name",
            "constraint_name",
            "column_name",
            "ordinal_position",
            "referenced_table_schema",
            "referenced_table_name",
            "referenced_column_name",
        ],
    ));
    parts.push(part(
        "referential_constraints",
        "constraint_schema = $1",
        &[
            "table_name",
            "constraint_name",
            "update_rule",
            "delete_rule",
            "match_option",
            "referenced_table_name",
        ],
    ));
    if shape.check_constraints {
        let columns: &[&str] = if flavor == MySqlFlavor::MariaDb {
            &["table_name", "constraint_name", "check_clause", "level"]
        } else {
            &["constraint_name", "check_clause"]
        };
        parts.push(part("check_constraints", "constraint_schema = $1", columns));
    }
    parts.push(part(
        "views",
        "table_schema = $1",
        &[
            "table_name",
            "view_definition",
            "check_option",
            "definer",
            "security_type",
        ],
    ));
    parts.push(part(
        "routines",
        "routine_schema = $1",
        &[
            "routine_name",
            "routine_type",
            "dtd_identifier",
            "routine_definition",
            "routine_comment",
            "definer",
            "security_type",
            "is_deterministic",
            "last_altered",
        ],
    ));
    parts.push(part(
        "parameters",
        "specific_schema = $1",
        &[
            "specific_name",
            "routine_type",
            "ordinal_position",
            "parameter_mode",
            "parameter_name",
            "dtd_identifier",
        ],
    ));
    parts.push(part(
        "triggers",
        "trigger_schema = $1",
        &[
            "trigger_name",
            "event_manipulation",
            "event_object_table",
            "action_timing",
            "action_statement",
            "definer",
        ],
    ));
    parts.push(part(
        "events",
        "event_schema = $1",
        &[
            "event_name",
            "definer",
            "event_type",
            "execute_at",
            "interval_value",
            "interval_field",
            "starts",
            "ends",
            "status",
            "event_definition",
            "event_comment",
        ],
    ));
    format!("SELECT {}", parts.join(",\n       "))
}

/// FNV-1a over the parts' text: the digests are already strong, this only folds them to one value.
fn fold(parts: &[Option<String>]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_deref().unwrap_or("-").bytes().chain([0x1f]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// The change detector of `schema`.
pub async fn fingerprint(conn: &mut Connection, schema: &str) -> Result<u64, MySqlError> {
    let flavor = conn
        .info()
        .mysql
        .as_ref()
        .map(|m| m.flavor)
        .ok_or_else(|| MySqlError::Protocol("the session has no MySQL server facts".into()))?;
    let shape = catalog_shape(conn).await?;
    match conn
        .run(&statement(flavor, shape), &[Some(schema.to_owned())], None)
        .await?
    {
        Outcome::Rows { rows, .. } => match rows.first() {
            Some(row) => Ok(fold(row)),
            None => Err(MySqlError::Protocol(
                "the fingerprint query returned no row".into(),
            )),
        },
        Outcome::Done { .. } => Err(MySqlError::Protocol(
            "the fingerprint query returned no result set".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statement_follows_the_catalog_shape_and_binds_only_the_schema() {
        let mysql8 = statement(
            MySqlFlavor::MySql,
            CatalogShape {
                check_constraints: true,
                index_expressions: true,
                enforced: true,
                check_levels: false,
            },
        );
        assert!(mysql8.contains("expression") && mysql8.contains("enforced"));
        assert!(mysql8.contains("information_schema.check_constraints"));
        assert!(!mysql8.contains("level"), "MySQL checks have no level");
        let mariadb = statement(
            MySqlFlavor::MariaDb,
            CatalogShape {
                check_constraints: true,
                check_levels: true,
                ..CatalogShape::default()
            },
        );
        assert!(mariadb.contains("level") && !mariadb.contains("enforced"));
        let old = statement(MySqlFlavor::MySql, CatalogShape::default());
        assert!(
            !old.contains("check_constraints"),
            "no check table, no read of it"
        );
        for sql in [&mysql8, &mariadb, &old] {
            assert!(sql.contains("$1"));
            assert!(!sql.contains("$2"), "one parameter, the schema");
            // Newer MySQL 9 releases have neither built in.
            assert!(!sql.contains("MD5(") && !sql.contains("SHA1("));
        }
    }

    #[test]
    fn folding_depends_on_every_part_and_their_order() {
        let a = [Some("1:2".to_owned()), Some("3:4".to_owned())];
        let swapped = [Some("3:4".to_owned()), Some("1:2".to_owned())];
        let merged = [Some("1:23:4".to_owned()), None];
        assert_eq!(fold(&a), fold(&a));
        assert_ne!(fold(&a), fold(&swapped));
        assert_ne!(fold(&a), fold(&merged));
        assert_ne!(fold(&[None]), fold(&[Some(String::new())]));
    }
}
