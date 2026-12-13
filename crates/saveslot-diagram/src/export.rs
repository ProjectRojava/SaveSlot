//! A diagram as SVG, PNG, Mermaid `erDiagram`, PlantUML and DBML. Names and types come from the
//! server, so every format escapes or rewrites what would break it.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use resvg::{tiny_skia, usvg};

use crate::catalog::{Catalog, Link, TableId};
use crate::layout::{Point, Rect, end_marks, rects, route};
use crate::scene::{CHAR_WIDTH, HEADER_HEIGHT, PADDING, ROW_HEIGHT, Scene};

/// A PNG is scaled down to fit this.
pub const MAX_PNG_SIDE: u32 = 8192;
const MARGIN: f32 = 40.0;
const MARKER_WIDTH: f32 = 6.0 * CHAR_WIDTH;

fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Not allowed in XML at all.
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `text` cut to what fits in `width`.
fn fit(text: &str, width: f32) -> String {
    let room = (width / CHAR_WIDTH).max(1.0) as usize;
    if text.chars().count() <= room {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The diagram with its boxes at `positions`.
pub fn svg(scene: &Scene, positions: &[Point]) -> String {
    let rects = rects(scene, positions);
    let paths = route(scene, &rects);
    let mut around = rects.clone();
    for p in paths.iter().flatten() {
        around.push(Rect {
            x: p.x,
            y: p.y,
            w: 0.0,
            h: 0.0,
        });
    }
    let bounds = Rect::around(&around);
    let (w, h) = (bounds.w + 2.0 * MARGIN, bounds.h + 2.0 * MARGIN);
    let mut out = String::new();
    // Writing to a `String` cannot fail.
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" \
         viewBox=\"{:.0} {:.0} {w:.0} {h:.0}\" font-family=\"monospace\" font-size=\"12\">\n\
         <rect x=\"{:.0}\" y=\"{:.0}\" width=\"{w:.0}\" height=\"{h:.0}\" fill=\"#ffffff\"/>\n",
        bounds.x - MARGIN,
        bounds.y - MARGIN,
        bounds.x - MARGIN,
        bounds.y - MARGIN,
    );
    for (edge, path) in scene.edges.iter().zip(&paths) {
        let points: Vec<String> = path
            .iter()
            .map(|p| format!("{:.1},{:.1}", p.x, p.y))
            .collect();
        let dash = if edge.virtual_key {
            " stroke-dasharray=\"6 4\""
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "<polyline fill=\"none\" stroke=\"#64748b\"{dash} points=\"{}\"/>",
            points.join(" ")
        );
        for (a, b) in end_marks(edge, path) {
            let _ = writeln!(
                out,
                "<line stroke=\"#64748b\" x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\"/>",
                a.x, a.y, b.x, b.y
            );
        }
    }
    for (node, r) in scene.boxes.iter().zip(&rects) {
        let _ = writeln!(
            out,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"#ffffff\" \
             stroke=\"#334155\"/>\n<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" \
             height=\"{HEADER_HEIGHT}\" fill=\"#e2e8f0\" stroke=\"#334155\"/>\n\
             <text x=\"{:.1}\" y=\"{:.1}\" font-weight=\"bold\">{}</text>",
            r.x,
            r.y,
            r.w,
            r.h,
            r.x,
            r.y,
            r.w,
            r.x + PADDING,
            r.y + 18.0,
            xml(&fit(&node.title, r.w - 2.0 * PADDING))
        );
        for (i, row) in node.rows.iter().enumerate() {
            let y = r.y + HEADER_HEIGHT + i as f32 * ROW_HEIGHT + 13.0;
            let name_x = r.x + PADDING + MARKER_WIDTH;
            let room = r.w - 2.0 * PADDING - MARKER_WIDTH;
            let name = fit(&row.name, room * 0.6);
            let type_room = room - (name.chars().count() + 1) as f32 * CHAR_WIDTH;
            let _ = writeln!(
                out,
                "<text x=\"{:.1}\" y=\"{y:.1}\" fill=\"#64748b\">{}</text>\n\
                 <text x=\"{name_x:.1}\" y=\"{y:.1}\">{}</text>\n\
                 <text x=\"{:.1}\" y=\"{y:.1}\" fill=\"#64748b\" text-anchor=\"end\">{}</text>",
                r.x + PADDING,
                xml(&row.marker),
                xml(&name),
                r.x + r.w - PADDING,
                xml(&fit(&row.type_text, type_room))
            );
        }
    }
    out.push_str("</svg>\n");
    out
}

#[derive(Debug, Clone)]
pub struct Png {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The diagram was larger than [`MAX_PNG_SIDE`] and was shrunk to fit.
    pub scaled_down: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PngError {
    #[error("the diagram could not be drawn: {0}")]
    Draw(String),
}

/// Rasterise a diagram made by [`svg`], with the system's fonts.
pub fn png(svg: &str) -> Result<Png, PngError> {
    let mut options = usvg::Options::default();
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    options.fontdb = Arc::new(fonts);
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| PngError::Draw(e.to_string()))?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    let scale = (MAX_PNG_SIDE as f32 / longest).min(1.0);
    let side = |v: f32| ((v * scale).round() as u32).clamp(1, MAX_PNG_SIDE);
    let (width, height) = (side(size.width()), side(size.height()));
    let mut pixels = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| PngError::Draw(format!("{width} × {height} is not a usable size")))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );
    let bytes = pixels
        .encode_png()
        .map_err(|e| PngError::Draw(e.to_string()))?;
    Ok(Png {
        bytes,
        width,
        height,
        scaled_down: scale < 1.0,
    })
}

fn links<'a>(
    catalog: &'a Catalog,
    tables: &'a BTreeSet<TableId>,
) -> impl Iterator<Item = &'a Link> {
    catalog
        .links
        .iter()
        .filter(|l| tables.contains(&l.from) && tables.contains(&l.to))
}

fn one_line(text: &str, banned: &[char]) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || banned.contains(&c) {
                '\''
            } else {
                c
            }
        })
        .collect()
}

/// A Mermaid attribute type or name: one word of ASCII letters, digits and `_-[]()`.
fn mermaid_word(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| match c {
            ',' => '-',
            c if c.is_ascii_alphanumeric() || "_-[]()".contains(c) => c,
            _ => '_',
        })
        .collect();
    if !out.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        out.insert(0, '_');
    }
    out
}

pub fn mermaid(catalog: &Catalog, tables: &BTreeSet<TableId>) -> String {
    let mut used = BTreeSet::new();
    let mut names = std::collections::BTreeMap::new();
    for id in tables {
        let base = one_line(&id.qualified(), &['"', '%', '\\']);
        let mut name = base.clone();
        let mut n = 1;
        while !used.insert(name.clone()) {
            n += 1;
            name = format!("{base} #{n}");
        }
        names.insert(id, name);
    }
    let mut out = String::from("erDiagram\n");
    for (id, name) in &names {
        let Some(table) = catalog.tables.get(id) else {
            continue;
        };
        let _ = writeln!(out, "    \"{name}\" {{");
        for c in &table.columns {
            let (ty, column) = (mermaid_word(&c.type_name), mermaid_word(&c.name));
            let keys: Vec<&str> = [
                (c.primary_key, "PK"),
                (c.foreign_key, "FK"),
                (c.unique, "UK"),
            ]
            .into_iter()
            .filter_map(|(on, k)| on.then_some(k))
            .collect();
            let mut line = format!("        {ty} {column}");
            if !keys.is_empty() {
                let _ = write!(line, " {}", keys.join(", "));
            }
            // Say what the name really is where it had to be rewritten.
            if column != c.name {
                let _ = write!(line, " \"{}\"", one_line(&c.name, &['"', '%']));
            }
            let _ = writeln!(out, "{line}");
        }
        out.push_str("    }\n");
    }
    for l in links(catalog, tables) {
        let (Some(parent), Some(child)) = (names.get(&l.to), names.get(&l.from)) else {
            continue;
        };
        let one = if l.optional { "|o" } else { "||" };
        let line = if l.virtual_key { ".." } else { "--" };
        let many = if l.one_to_one { "o|" } else { "o{" };
        let _ = writeln!(
            out,
            "    \"{parent}\" {one}{line}{many} \"{child}\" : \"{}\"",
            one_line(&l.from_columns.join(", "), &['"', '%'])
        );
    }
    out
}

pub fn plantuml(catalog: &Catalog, tables: &BTreeSet<TableId>) -> String {
    let aliases: std::collections::BTreeMap<&TableId, usize> = tables.iter().zip(0..).collect();
    let member = |text: &str| one_line(text, &['{', '}']);
    let mut out = String::from("@startuml\nhide circle\nskinparam linetype ortho\n");
    for (id, alias) in &aliases {
        let Some(table) = catalog.tables.get(*id) else {
            continue;
        };
        let _ = writeln!(
            out,
            "entity \"{}\" as e{alias} {{",
            one_line(&id.qualified(), &['"'])
        );
        for c in &table.columns {
            let mandatory = if c.nullable { "" } else { "* " };
            let mut line = format!(
                "  {mandatory}{} : {}",
                member(&c.name),
                member(&c.type_name)
            );
            for (on, tag) in [
                (c.primary_key, "PK"),
                (c.foreign_key, "FK"),
                (c.unique, "U"),
            ] {
                if on {
                    let _ = write!(line, " <<{tag}>>");
                }
            }
            let _ = writeln!(out, "{line}");
        }
        out.push_str("}\n");
    }
    for l in links(catalog, tables) {
        let (Some(parent), Some(child)) = (aliases.get(&l.to), aliases.get(&l.from)) else {
            continue;
        };
        let one = if l.optional { "|o" } else { "||" };
        let line = if l.virtual_key { ".." } else { "--" };
        let many = if l.one_to_one { "o|" } else { "o{" };
        let _ = writeln!(
            out,
            "e{parent} {one}{line}{many} e{child} : {}",
            member(&l.from_columns.join(", "))
        );
    }
    out.push_str("@enduml\n");
    out
}

fn dbml_name(text: &str) -> String {
    format!("\"{}\"", one_line(text, &['"']))
}

pub fn dbml(catalog: &Catalog, tables: &BTreeSet<TableId>) -> String {
    let table_name = |id: &TableId| format!("{}.{}", dbml_name(&id.schema), dbml_name(&id.name));
    let mut out = String::new();
    for id in tables {
        let Some(table) = catalog.tables.get(id) else {
            continue;
        };
        let _ = writeln!(out, "Table {} {{", table_name(id));
        let key: Vec<String> = table
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| dbml_name(&c.name))
            .collect();
        for c in &table.columns {
            let mut settings = Vec::new();
            // A key over several columns is declared on the table.
            if c.primary_key && key.len() == 1 {
                settings.push("pk");
            }
            if c.unique {
                settings.push("unique");
            }
            if !c.nullable {
                settings.push("not null");
            }
            let mut line = format!("  {} {}", dbml_name(&c.name), dbml_name(&c.type_name));
            if !settings.is_empty() {
                let _ = write!(line, " [{}]", settings.join(", "));
            }
            let _ = writeln!(out, "{line}");
        }
        if key.len() > 1 {
            let _ = writeln!(out, "\n  indexes {{\n    ({}) [pk]\n  }}", key.join(", "));
        }
        out.push_str("}\n\n");
    }
    for l in links(catalog, tables) {
        let end = |id: &TableId, columns: &[String]| {
            let names: Vec<String> = columns.iter().map(|c| dbml_name(c)).collect();
            match names.as_slice() {
                [one] => format!("{}.{one}", table_name(id)),
                _ => format!("{}.({})", table_name(id), names.join(", ")),
            }
        };
        let kind = if l.one_to_one { "-" } else { ">" };
        let note = if l.virtual_key { " // virtual" } else { "" };
        let _ = writeln!(
            out,
            "Ref: {} {kind} {}{note}",
            end(&l.from, &l.from_columns),
            end(&l.to, &l.to_columns)
        );
    }
    out
}
