//! SaveSlot's asset source: the pixel icon set (`icons/pixel/<stem>.svg`, drawn for the pixel
//! themes) layered over GPUI Kit's full Lucide catalogue, and the path mapping the icon resolver
//! uses while a pixel theme is live (`theme::install_icon_resolver`).
//!
//! Icons keep their Lucide names, so no call site changes: under a pixel theme the resolver turns
//! `icons/<stem>.svg` into `icons/pixel/<stem>.svg`, for SaveSlot's icons and the library's own
//! alike. Most drawings are Pixelarticons (MIT, see `THIRD-PARTY-NOTICES.md`); the rest are
//! SaveSlot's, on the same 24-unit grid.
//!
//! The database engines have icons of their own (ADR-088), drawn twice: in pixels with the rest of
//! that set, and in lines (`icons/engine/`, see [`crate::engine_icon`]) to sit beside Lucide in the
//! other themes.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// The asset source the app runs with: pixel icons first, everything else from GPUI Kit.
pub struct Assets;

const PIXEL_PREFIX: &str = "icons/pixel/";
const MISSING_PATH: &str = "icons/pixel/missing.svg";

/// Drawn in place of an icon the pixel set lacks: a plain outlined square, so a gap is visible
/// rather than blank (the table test keeps the set complete for every icon the app draws).
const MISSING_ICON: &[u8] = include_bytes!("../assets/icons/pixel/missing.svg");

macro_rules! pixel_icons {
    ($($stem:literal),* $(,)?) => {
        &[$(($stem, include_bytes!(concat!("../assets/icons/pixel/", $stem, ".svg")))),*]
    };
}

/// Lucide file stem → pixel SVG, sorted by stem (looked up by binary search).
pub const PIXEL_ICONS: &[(&str, &[u8])] = pixel_icons![
    "activity",
    "arrow-down",
    "arrow-down-left",
    "arrow-left",
    "arrow-right",
    "arrow-right-left",
    "arrow-up",
    "arrow-up-down",
    "arrow-up-right",
    "asterisk",
    "ban",
    "book-open",
    "bookmark-check",
    "bookmark-plus",
    "braces",
    "breakpoint",
    "cable",
    "calendar",
    "case-sensitive",
    "chart-line",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "chevrons-up-down",
    "circle-alert",
    "circle-check",
    "circle-slash",
    "circle-stop",
    "circle-x",
    "clock",
    "clock-arrow-left",
    "close",
    "columns-3",
    "copy",
    "cpu",
    "database",
    "delete",
    "download",
    "ellipsis",
    "engine-cockroachdb",
    "engine-duckdb",
    "engine-mariadb",
    "engine-mysql",
    "engine-mysql-wave",
    "engine-postgresql",
    "engine-sqlite",
    "equal",
    "eraser",
    "external-link",
    "eye",
    "eye-off",
    "file-box",
    "file-braces",
    "file-code",
    "file-plus",
    "file-spreadsheet",
    "file-text",
    "fingerprint-pattern",
    "flask-conical",
    "folder",
    "folder-open",
    "folder-plus",
    "funnel",
    "funnel-x",
    "git-compare",
    "github",
    "globe",
    "inbox",
    "info",
    "inspector",
    "key-round",
    "keyboard",
    "layers",
    "link",
    "list-collapse",
    "list-ordered",
    "list-todo",
    "list-tree",
    "list-video",
    "list-x",
    "loader",
    "lock",
    "map",
    "maximize",
    "memory-stick",
    "mic",
    "minimize",
    "minus",
    "monitor",
    "moon",
    "network",
    "palette",
    "panel-bottom",
    "panel-bottom-open",
    "panel-left",
    "panel-left-close",
    "panel-left-open",
    "panel-right",
    "panel-right-close",
    "panel-right-open",
    "parentheses",
    "pencil",
    "pencil-line",
    "pin",
    "pin-off",
    "play",
    "plug",
    "plug-zap",
    "plus",
    "puzzle",
    "radio",
    "rectangle-vertical",
    "refresh-cw",
    "replace",
    "rotate-ccw-clock",
    "rows-3",
    "rss",
    "scroll-text",
    "search",
    "server",
    "settings",
    "shapes",
    "shield-alert",
    "shield-check",
    "shield-off",
    "sigma",
    "sliders-horizontal",
    "sort-ascending",
    "sort-descending",
    "square",
    "square-function",
    "square-plus",
    "square-terminal",
    "star",
    "star-fill",
    "sun",
    "table",
    "table-2",
    "tag",
    "trash",
    "triangle-alert",
    "undo-2",
    "unplug",
    "user",
    "wand-sparkles",
    "waypoints",
    "window-close",
    "window-maximize",
    "window-minimize",
    "window-restore",
    "workflow",
    "wrench",
    "x",
    "zap",
];

fn pixel_icon(stem: &str) -> Option<&'static [u8]> {
    let i = PIXEL_ICONS.binary_search_by(|(s, _)| (*s).cmp(stem)).ok()?;
    PIXEL_ICONS.get(i).map(|(_, bytes)| *bytes)
}

/// The pixel path to draw for the Lucide icon at `path` (`icons/<stem>.svg`): its pixel drawing,
/// or the stand-in when there is none. Paths outside `icons/` are not icons and stay as they are.
pub fn pixel_icon_path(path: &str) -> Option<SharedString> {
    let file = path.strip_prefix("icons/")?;
    let drawn = file
        .strip_suffix(".svg")
        .filter(|stem| pixel_icon(stem).is_some());
    Some(match drawn {
        Some(stem) => format!("{PIXEL_PREFIX}{stem}.svg").into(),
        None => SharedString::new_static(MISSING_PATH),
    })
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == MISSING_PATH {
            return Ok(Some(Cow::Borrowed(MISSING_ICON)));
        }
        if let Some(bytes) = path
            .strip_prefix(PIXEL_PREFIX)
            .and_then(|file| file.strip_suffix(".svg"))
            .and_then(pixel_icon)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = path
            .strip_prefix("icons/")
            .and_then(|file| file.strip_suffix(".svg"))
            .and_then(crate::engine_icon::line_svg)
        {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::*;

    /// Every `IconName` variant named in the `.rs` files under `dir`.
    fn icon_variants(dir: &Path, out: &mut BTreeSet<String>) {
        let entries = std::fs::read_dir(dir).expect("the source tree is readable");
        for entry in entries {
            let path = entry.expect("the source tree is readable").path();
            if path.is_dir() {
                icon_variants(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("source files are UTF-8");
                for (at, marker) in text.match_indices("IconName::") {
                    let name: String = text[at + marker.len()..]
                        .chars()
                        .take_while(char::is_ascii_alphanumeric)
                        .collect();
                    if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                        out.insert(name);
                    }
                }
            }
        }
    }

    /// Lucide's file stem for a variant: a hyphen before a capital or digit run that follows a
    /// lower-case letter and before a capital that follows a digit (`Table2` → `table-2`).
    fn lucide_stem(variant: &str) -> String {
        let mut out = String::new();
        let mut prev: Option<char> = None;
        for c in variant.chars() {
            if let Some(p) = prev {
                let upper_after =
                    c.is_ascii_uppercase() && (p.is_ascii_lowercase() || p.is_ascii_digit());
                let digit_after = c.is_ascii_digit() && p.is_ascii_lowercase();
                if upper_after || digit_after {
                    out.push('-');
                }
            }
            out.push(c.to_ascii_lowercase());
            prev = Some(c);
        }
        out
    }

    fn table_stems() -> Vec<&'static str> {
        PIXEL_ICONS.iter().map(|(stem, _)| *stem).collect()
    }

    #[test]
    fn the_kebab_rule_matches_lucide_names() {
        assert_eq!(lucide_stem("ChevronDown"), "chevron-down");
        assert_eq!(lucide_stem("Table2"), "table-2");
        assert_eq!(lucide_stem("Columns3"), "columns-3");
        assert_eq!(lucide_stem("X"), "x");
    }

    #[test]
    fn every_icon_the_app_and_library_draw_has_a_pixel_icon() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut variants = BTreeSet::new();
        icon_variants(&root.join("src"), &mut variants);
        icon_variants(&root.join("../../vendor/gpui-component/src"), &mut variants);
        assert!(variants.len() > 100, "found only {} icons", variants.len());
        let table = table_stems();
        let mut missing = Vec::new();
        for variant in &variants {
            let stem = lucide_stem(variant);
            assert!(
                matches!(
                    gpui_kit::assets::AllAssets.load(&format!("icons/{stem}.svg")),
                    Ok(Some(_))
                ),
                "{variant} → {stem}: not a Lucide icon, so the kebab rule is wrong for it"
            );
            if !table.contains(&stem.as_str()) {
                missing.push(stem);
            }
        }
        assert!(missing.is_empty(), "no pixel icon for {missing:?}");
    }

    #[test]
    fn the_table_and_the_folder_agree() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/pixel");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .expect("the pixel icon folder exists")
            .map(|e| e.expect("the pixel icon folder is readable").file_name())
            .filter_map(|n| n.to_str()?.strip_suffix(".svg").map(str::to_owned))
            .filter(|stem| stem != "missing")
            .collect();
        files.sort();
        let table = table_stems();
        assert!(
            table.windows(2).all(|w| w[0] < w[1]),
            "PIXEL_ICONS is sorted by stem with no duplicates"
        );
        assert_eq!(table, files);
    }

    #[test]
    fn pixel_icon_path_maps_known_unknown_and_foreign_paths() {
        assert_eq!(
            pixel_icon_path("icons/check.svg").as_deref(),
            Some("icons/pixel/check.svg")
        );
        assert_eq!(
            pixel_icon_path("icons/zzz.svg").as_deref(),
            Some("icons/pixel/missing.svg")
        );
        assert_eq!(pixel_icon_path("anim/x.png"), None);
    }

    #[test]
    fn the_asset_source_serves_pixel_icons_and_delegates_the_rest() {
        for path in [
            "icons/pixel/check.svg",
            "icons/pixel/missing.svg",
            "icons/check.svg",
        ] {
            assert!(
                matches!(Assets.load(path), Ok(Some(bytes)) if bytes.starts_with(b"<svg")),
                "{path}"
            );
        }
        assert_eq!(
            Assets.list("icons/").map(|l| l.len()).ok(),
            gpui_kit::assets::AllAssets
                .list("icons/")
                .map(|l| l.len())
                .ok()
        );
    }
}
