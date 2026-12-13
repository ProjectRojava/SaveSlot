//! Foreign-key navigation (Phase 12e, ADR-040): from a row, the rows it references and the rows
//! that reference it. [`fk_links`] is the single lookup of a table's links in both directions,
//! the place Phase 14's virtual foreign keys join; [`row_filters`] turns one row's key values into
//! filter-by-value conditions on the other table, so navigation reuses the parameterised filter
//! path (ADR-037) and a navigated tab is an ordinary filtered table tab.

use crate::describe::{ForeignKeyDef, TableDescription};
use crate::filter::{ValueFilter, ValueOp};
use crate::schema::{RelationKind, RelationRef};
use crate::virtual_schema::VirtualForeignKey;

/// Which way a link points from the table it was looked up for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// This table's key references another table's row ("go to referenced row").
    Outgoing,
    /// Another table's key references this table's row ("show referencing rows").
    Incoming,
}

/// One foreign key seen from one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FkLink {
    pub name: String,
    pub direction: Direction,
    /// This table's columns whose values the navigation reads, pairwise with `other_columns`.
    pub columns: Vec<String>,
    /// The table navigated to.
    pub other: RelationRef,
    /// The other table's columns that are filtered on.
    pub other_columns: Vec<String>,
    /// Declared in SaveSlot, not in the database.
    pub is_virtual: bool,
}

impl FkLink {
    /// A menu label: `customers (customer_id)` going out, `orders.customer_id` coming in.
    pub fn label(&self) -> String {
        let label = match self.direction {
            Direction::Outgoing => {
                format!("{} ({})", self.other.name, self.columns.join(", "))
            }
            Direction::Incoming => format!(
                "{}.{}",
                self.other.name,
                match self.other_columns.as_slice() {
                    [one] => one.clone(),
                    many => format!("({})", many.join(", ")),
                }
            ),
        };
        if self.is_virtual {
            format!("{label} (virtual)")
        } else {
            label
        }
    }
}

/// Why a row cannot be navigated through a link.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NavError {
    /// A key column is NULL: under the SQL default (`MATCH SIMPLE`) the row references nothing,
    /// and no row can reference it through that column.
    #[error("{0} is NULL, so there is no row to go to")]
    NullKey(String),
    /// The row's value of a key column is not known (not loaded, or the column is hidden).
    #[error("the value of {0} is not available")]
    MissingValue(String),
}

/// Every foreign key of `desc` in both directions, outgoing first, each in the server's order,
/// then the virtual keys.
pub fn fk_links(desc: &TableDescription, declared: &[VirtualForeignKey]) -> Vec<FkLink> {
    let database = &desc.object.database;
    let relation = |schema: &str, name: &str| RelationRef {
        database: database.clone(),
        schema: schema.to_owned(),
        name: name.to_owned(),
        kind: RelationKind::Table,
    };
    let outgoing = desc.foreign_keys.iter().map(|f: &ForeignKeyDef| FkLink {
        name: f.name.clone(),
        direction: Direction::Outgoing,
        columns: f.columns.clone(),
        other: relation(&f.ref_schema, &f.ref_table),
        other_columns: f.ref_columns.clone(),
        is_virtual: false,
    });
    let incoming = desc.referenced_by.iter().map(|f| FkLink {
        name: f.name.clone(),
        direction: Direction::Incoming,
        columns: f.ref_columns.clone(),
        other: relation(&f.schema, &f.table),
        other_columns: f.columns.clone(),
        is_virtual: false,
    });
    let mine =
        |schema: &str, table: &str| schema == desc.object.schema && table == desc.object.name;
    let in_database = || declared.iter().filter(|k| k.database == *database);
    let virtual_out = in_database()
        .filter(|k| mine(&k.schema, &k.table))
        .map(|k| FkLink {
            name: k.name(),
            direction: Direction::Outgoing,
            columns: k.columns.clone(),
            other: relation(&k.ref_schema, &k.ref_table),
            other_columns: k.ref_columns.clone(),
            is_virtual: true,
        });
    let virtual_in = in_database()
        .filter(|k| mine(&k.ref_schema, &k.ref_table))
        .map(|k| FkLink {
            name: k.name(),
            direction: Direction::Incoming,
            columns: k.ref_columns.clone(),
            other: relation(&k.schema, &k.table),
            other_columns: k.columns.clone(),
            is_virtual: true,
        });
    outgoing
        .chain(incoming)
        .chain(virtual_out)
        .chain(virtual_in)
        .collect()
}

/// The links whose columns include `column`, for "go to referenced row" on that cell.
pub fn outgoing_through<'a>(links: &'a [FkLink], column: &str) -> Vec<&'a FkLink> {
    links
        .iter()
        .filter(|l| l.direction == Direction::Outgoing && l.columns.iter().any(|c| c == column))
        .collect()
}

/// Conditions on `link.other` selecting the rows linked to one row of `desc`. `value` gives the
/// row's text for a column of `desc` (`Some(None)` is NULL, `None` not available). Values are
/// typed with this table's column types: the two sides of a foreign key are comparable.
pub fn row_filters(
    desc: &TableDescription,
    link: &FkLink,
    value: impl Fn(&str) -> Option<Option<String>>,
) -> Result<Vec<ValueFilter>, NavError> {
    link.columns
        .iter()
        .zip(&link.other_columns)
        .map(|(this, other)| {
            let v = value(this)
                .ok_or_else(|| NavError::MissingValue(this.clone()))?
                .ok_or_else(|| NavError::NullKey(this.clone()))?;
            let type_name = desc
                .column(this)
                .map(|c| c.type_name.clone())
                .ok_or_else(|| NavError::MissingValue(this.clone()))?;
            Ok(ValueFilter {
                column: other.clone(),
                type_name,
                op: ValueOp::Eq,
                values: vec![v],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::ColumnDef;

    fn fk(name: &str, from: (&str, &[&str]), to: (&str, &[&str])) -> ForeignKeyDef {
        let cols = |c: &[&str]| c.iter().map(|s| (*s).to_owned()).collect();
        ForeignKeyDef {
            name: name.into(),
            schema: "public".into(),
            table: from.0.into(),
            columns: cols(from.1),
            ref_schema: "public".into(),
            ref_table: to.0.into(),
            ref_columns: cols(to.1),
            on_update: "NO ACTION".into(),
            on_delete: "NO ACTION".into(),
            definition: String::new(),
        }
    }

    fn column(name: &str, type_name: &str) -> ColumnDef {
        ColumnDef {
            ordinal: 0,
            name: name.into(),
            type_name: type_name.into(),
            type_oid: 0,
            nullable: true,
            default: None,
            generated: crate::describe::Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    /// `orders(id, customer_id → customers.id, (region, code) → shops(region, code))`, referenced by
    /// `order_items.order_id`.
    fn orders() -> TableDescription {
        TableDescription {
            object: crate::model::ObjectRef {
                database: "db".into(),
                schema: "public".into(),
                name: "orders".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![
                column("id", "bigint"),
                column("customer_id", "integer"),
                column("region", "text"),
                column("code", "smallint"),
            ],
            primary_key: None,
            unique_keys: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: crate::describe::RowIdentity::PrimaryKey(vec!["id".into()]),
            foreign_keys: vec![
                fk(
                    "orders_customer",
                    ("orders", &["customer_id"]),
                    ("customers", &["id"]),
                ),
                fk(
                    "orders_shop",
                    ("orders", &["region", "code"]),
                    ("shops", &["region", "code"]),
                ),
            ],
            referenced_by: vec![fk(
                "items_order",
                ("order_items", &["order_id"]),
                ("orders", &["id"]),
            )],
        }
    }

    fn row(r: &[(&str, Option<&str>)]) -> impl Fn(&str) -> Option<Option<String>> {
        let r: Vec<(String, Option<String>)> = r
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect();
        move |c| r.iter().find(|(k, _)| k == c).map(|(_, v)| v.clone())
    }

    #[test]
    fn links_come_in_both_directions_with_this_tables_columns_first() {
        let links = fk_links(&orders(), &[]);
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].label(), "customers (customer_id)");
        assert_eq!(links[2].direction, Direction::Incoming);
        assert_eq!(links[2].columns, ["id"]);
        assert_eq!(links[2].other.name, "order_items");
        assert_eq!(links[2].label(), "order_items.order_id");
        assert_eq!(outgoing_through(&links, "code")[0].name, "orders_shop");
        assert!(outgoing_through(&links, "id").is_empty());
    }

    #[test]
    fn a_row_becomes_typed_equality_filters_on_the_other_table() {
        let d = orders();
        let links = fk_links(&d, &[]);
        let r = row(&[
            ("id", Some("7")),
            ("customer_id", Some("42")),
            ("region", Some("eu")),
            ("code", Some("3")),
        ]);
        let single = row_filters(&d, &links[0], &r).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(
            (
                single[0].column.as_str(),
                single[0].type_name.as_str(),
                single[0].op
            ),
            ("id", "integer", ValueOp::Eq)
        );
        assert_eq!(single[0].values, ["42"]);
        let composite = row_filters(&d, &links[1], &r).unwrap();
        assert_eq!(
            composite.iter().map(|f| f.label()).collect::<Vec<_>>(),
            ["region = eu", "code = 3"]
        );
        let incoming = row_filters(&d, &links[2], &r).unwrap();
        assert_eq!(incoming[0].label(), "order_id = 7");
        assert_eq!(incoming[0].type_name, "bigint");
    }

    #[test]
    fn a_null_or_unknown_key_value_navigates_nowhere() {
        let d = orders();
        let links = fk_links(&d, &[]);
        let half_null = row(&[("region", Some("eu")), ("code", None)]);
        assert_eq!(
            row_filters(&d, &links[1], &half_null),
            Err(NavError::NullKey("code".into()))
        );
        assert_eq!(
            row_filters(&d, &links[0], row(&[])),
            Err(NavError::MissingValue("customer_id".into()))
        );
    }
}
