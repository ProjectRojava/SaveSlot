//! User extractors (Phase 13d, ADR-050): the shipped example templates plus the `*.jinja` files
//! in the config folder's `extractors/`, compiled once and shared app-wide. The folder is read
//! again whenever a list is shown (Copy as, the Export dialog, the template editor), so a file
//! added or edited outside SaveSlot appears without a restart and without a file watcher.

use std::collections::BTreeSet;

use gpui_kit::{App, Global};
use saveslot_core::{Cell, ColumnMeta, EngineKind};
use saveslot_transfer::RowWriter as _;
use saveslot_transfer::template::{
    EXAMPLES, Template, TemplateError, TemplateSource, TemplateWriter,
};

use crate::state::AppState;

/// One extractor as the lists show it.
#[derive(Clone)]
pub struct Extractor {
    pub name: String,
    pub source: String,
    /// Shipped with SaveSlot (not a file in the folder).
    pub example: bool,
    pub compiled: Result<Template, TemplateError>,
}

#[derive(Default)]
pub struct Extractors {
    pub list: Vec<Extractor>,
    /// Files that could not be read, as `(name, reason)`.
    pub unreadable: Vec<(String, String)>,
    /// The names that come from the open workspace: those win over the user's.
    pub shared: BTreeSet<String>,
}

impl Global for Extractors {}

impl Extractors {
    /// Read the folder again and compile what changed.
    pub fn reload(cx: &mut App) -> &Extractors {
        let mut files = cx.global::<AppState>().store.read_extractor_files();
        let layer = crate::workspace_state::current(cx)
            .map(|w| {
                saveslot_store::read_workspace_folder(&w.read(cx).open.root, "extractors", "jinja")
            })
            .unwrap_or_default();
        let shared: BTreeSet<String> = layer.iter().map(|(n, _)| n.clone()).collect();
        files.retain(|(name, _)| !shared.contains(name));
        files.extend(layer.into_iter().map(|(n, text)| (n, Ok(text))));
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let old = cx.try_global::<Extractors>().map(|e| e.list.clone());
        let cached = |name: &str, source: &str| {
            old.as_ref()
                .and_then(|l| l.iter().find(|e| e.name == name && e.source == source))
                .map(|e| e.compiled.clone())
        };
        let mut list = Vec::new();
        let mut unreadable = Vec::new();
        for (name, read) in files {
            match read {
                Ok(source) => {
                    let compiled =
                        cached(&name, &source).unwrap_or_else(|| Template::compile(&name, &source));
                    list.push(Extractor {
                        name,
                        source,
                        example: false,
                        compiled,
                    });
                }
                Err(e) => unreadable.push((name, e.to_string())),
            }
        }
        for (name, source) in EXAMPLES {
            if list.iter().any(|e| e.name == name) {
                continue;
            }
            list.push(Extractor {
                name: name.to_owned(),
                source: source.to_owned(),
                example: true,
                compiled: cached(name, source).unwrap_or_else(|| Template::compile(name, source)),
            });
        }
        cx.set_global(Extractors {
            list,
            unreadable,
            shared,
        });
        cx.global::<Extractors>()
    }

    /// The compiled templates, by name (the ones with errors are left out).
    pub fn usable(cx: &mut App) -> Vec<Template> {
        Self::reload(cx)
            .list
            .iter()
            .filter_map(|e| e.compiled.as_ref().ok().cloned())
            .collect()
    }

    pub fn find(cx: &mut App, name: &str) -> Option<Template> {
        Self::usable(cx).into_iter().find(|t| t.name() == name)
    }
}

/// Render rows already in memory with `t` (Copy as, the editor's preview), stopping past `limit`
/// bytes.
pub fn render(
    t: &Template,
    source: TemplateSource,
    columns: &[ColumnMeta],
    rows: &[Vec<Cell>],
    limit: usize,
) -> Result<String, String> {
    let mut out = Vec::new();
    {
        let mut w = TemplateWriter::new(&mut out, t.clone(), source).with_limit(limit);
        let run = (|| {
            w.begin(columns)?;
            w.write_rows(rows)?;
            w.finish()
        })();
        run.map_err(|e| e.to_string())?;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// A small result for previewing a template when no grid is open.
pub fn sample() -> (Vec<ColumnMeta>, Vec<Vec<Cell>>, EngineKind) {
    let col = |name: &str, oid: u32, ty: &str| ColumnMeta {
        name: name.into(),
        type_oid: oid,
        type_name: Some(ty.into()),
        origin: None,
    };
    let columns = vec![
        col("id", 20, "int8"),
        col("name", 25, "text"),
        col("price", 1700, "numeric"),
        col("in_stock", 16, "bool"),
        col("added", 1082, "date"),
    ];
    let row = |v: [Option<&str>; 5]| v.iter().map(|c| c.map_or(Cell::Null, Cell::text)).collect();
    let rows = vec![
        row([
            Some("1"),
            Some("Tea"),
            Some("3.50"),
            Some("t"),
            Some("2026-01-31"),
        ]),
        row([
            Some("2"),
            Some("It's \"coffee\""),
            Some("12.00"),
            Some("f"),
            None,
        ]),
        row([Some("3"), None, None, None, Some("1999-12-31")]),
    ];
    // The default engine (PostgreSQL) quotes like the sample's types suggest.
    (columns, rows, Default::default())
}
