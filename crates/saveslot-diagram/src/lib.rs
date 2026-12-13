//! ER diagrams (Phase 14q, SC-9, SC-10): which tables and references a diagram shows
//! ([`Catalog`]), how they look ([`Scene`]), where they go ([`layout`], [`route`]) and the export
//! formats. Pure: no UI, no I/O beyond loading the system fonts to rasterise a PNG.

mod catalog;
mod export;
mod layout;
mod scene;

pub use catalog::{Catalog, Column, Link, Table, TableId};
pub use export::{MAX_PNG_SIDE, Png, PngError, dbml, mermaid, plantuml, png, svg};
pub use layout::{Point, Rect, arranged, end_marks, layout, rects, route};
pub use scene::{
    CHAR_WIDTH, Detail, Edge, HEADER_HEIGHT, NodeBox, PADDING, ROW_HEIGHT, Row, Scene,
};

#[cfg(test)]
mod tests;
