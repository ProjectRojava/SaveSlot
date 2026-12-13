//! What a diagram shows: one box per chosen table with the rows of its detail level, and one
//! edge per reference between chosen tables. Sizes are in diagram units (pixels at 100 %).

use std::collections::{BTreeMap, BTreeSet};

use crate::catalog::{Catalog, Column, TableId};

pub const HEADER_HEIGHT: f32 = 28.0;
pub const ROW_HEIGHT: f32 = 18.0;
/// The width a character is given: text is measured by count, so that the layout does not
/// depend on the fonts installed.
pub const CHAR_WIDTH: f32 = 7.2;
pub const PADDING: f32 = 8.0;
const MIN_WIDTH: f32 = 160.0;
const MAX_WIDTH: f32 = 420.0;
/// Marker column, in characters.
const MARKER_CHARS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Detail {
    #[default]
    All,
    Keys,
    Names,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// `PK`, `FK`, `U` or a combination.
    pub marker: String,
    pub name: String,
    /// The type, with `?` when the column is nullable.
    pub type_text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeBox {
    pub id: TableId,
    /// `schema.name`.
    pub title: String,
    pub rows: Vec<Row>,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    /// Indexes into [`Scene::boxes`]: the referencing table and the referenced one.
    pub from: usize,
    pub to: usize,
    /// The row each end attaches to; `None` attaches to the header.
    pub from_row: Option<usize>,
    pub to_row: Option<usize>,
    pub label: String,
    pub virtual_key: bool,
    pub one_to_one: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    pub boxes: Vec<NodeBox>,
    pub edges: Vec<Edge>,
}

impl Scene {
    pub fn new(catalog: &Catalog, tables: &BTreeSet<TableId>, detail: Detail) -> Self {
        let mut boxes = Vec::new();
        let mut shown: BTreeMap<&TableId, (usize, Vec<&str>)> = BTreeMap::new();
        for id in tables {
            let Some(table) = catalog.tables.get(id) else {
                continue;
            };
            let columns: Vec<&Column> = table
                .columns
                .iter()
                .filter(|c| match detail {
                    Detail::All => true,
                    Detail::Keys => c.primary_key || c.foreign_key || c.unique,
                    Detail::Names => false,
                })
                .collect();
            let rows: Vec<Row> = columns.iter().map(|c| row(c)).collect();
            let title = id.qualified();
            let widest = rows
                .iter()
                .map(|r| MARKER_CHARS + r.name.chars().count() + 2 + r.type_text.chars().count())
                .chain([title.chars().count()])
                .max()
                .unwrap_or(0);
            let width = (widest as f32 * CHAR_WIDTH + 2.0 * PADDING).clamp(MIN_WIDTH, MAX_WIDTH);
            let height = HEADER_HEIGHT + rows.len() as f32 * ROW_HEIGHT;
            shown.insert(
                id,
                (
                    boxes.len(),
                    columns.iter().map(|c| c.name.as_str()).collect(),
                ),
            );
            boxes.push(NodeBox {
                id: id.clone(),
                title,
                rows,
                width,
                height,
            });
        }
        let edges = catalog
            .links
            .iter()
            .filter_map(|link| {
                let (from, from_rows) = shown.get(&link.from)?;
                let (to, to_rows) = shown.get(&link.to)?;
                let at = |rows: &[&str], columns: &[String]| {
                    let first = columns.first()?;
                    rows.iter().position(|r| *r == first.as_str())
                };
                Some(Edge {
                    from: *from,
                    to: *to,
                    from_row: at(from_rows, &link.from_columns),
                    to_row: at(to_rows, &link.to_columns),
                    label: link.from_columns.join(", "),
                    virtual_key: link.virtual_key,
                    one_to_one: link.one_to_one,
                    optional: link.optional,
                })
            })
            .collect();
        Self { boxes, edges }
    }
}

fn row(c: &Column) -> Row {
    let marker: Vec<&str> = [
        (c.primary_key, "PK"),
        (c.foreign_key, "FK"),
        (c.unique, "U"),
    ]
    .into_iter()
    .filter_map(|(on, text)| on.then_some(text))
    .collect();
    Row {
        marker: marker.join(" "),
        name: c.name.clone(),
        type_text: if c.nullable {
            format!("{}?", c.type_name)
        } else {
            c.type_name.clone()
        },
    }
}
