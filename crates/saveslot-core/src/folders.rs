//! Data source folders (CN-1): a profile lives at a folder path like `Prod/EU`; folders nest and can
//! carry a colour tag that their profiles inherit. Pure logic, no I/O: path rules, the flattened
//! tree the connection manager draws, rename/move/delete, and colour inheritance.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{ConnectionProfile, EnvTag};

/// Deepest nesting allowed (`a/b/c/d/e/f/g/h`).
pub const MAX_FOLDER_DEPTH: usize = 8;
/// Longest single folder name, in characters.
pub const MAX_FOLDER_NAME: usize = 64;

/// A folder as saved: its path, and an optional colour its profiles inherit.
/// Folders that only exist as a profile's path need no entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderMeta {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<EnvTag>,
}

/// Clean a user-typed folder path: segments are trimmed, empty ones dropped (`" /a//b/ "` is
/// `a/b`). `Ok(None)` is the root (no folder). Errors say what to fix.
pub fn normalize_path(input: &str) -> Result<Option<String>, String> {
    let segments: Vec<&str> = input
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty() {
        return Ok(None);
    }
    if segments.len() > MAX_FOLDER_DEPTH {
        return Err(format!(
            "Folders can nest at most {MAX_FOLDER_DEPTH} levels."
        ));
    }
    for s in &segments {
        if s.chars().count() > MAX_FOLDER_NAME {
            return Err(format!(
                "A folder name can have at most {MAX_FOLDER_NAME} characters."
            ));
        }
        if s.chars().any(char::is_control) {
            return Err("A folder name cannot contain control characters.".into());
        }
    }
    Ok(Some(segments.join("/")))
}

/// The folder a path sits in (`a/b` is in `a`; `a` is in the root).
pub fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(p, _)| p)
}

/// The last segment of a path.
pub fn leaf(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, l)| l)
}

/// `path` equals `folder` or lies inside it.
pub fn is_within(path: &str, folder: &str) -> bool {
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Move `path` when the folder `from` is renamed or moved to `to` (`None` = the root). A path
/// outside `from` is returned unchanged.
pub fn rebase(path: &str, from: &str, to: Option<&str>) -> Option<String> {
    if !is_within(path, from) {
        return Some(path.to_owned());
    }
    let rest = &path[from.len()..];
    match to {
        Some(to) => Some(format!("{to}{rest}")),
        None => {
            let rest = rest.trim_start_matches('/');
            (!rest.is_empty()).then(|| rest.to_owned())
        }
    }
}

/// The colour a profile shows: its own when set, otherwise the nearest folder colour above it.
pub fn effective_color(own: EnvTag, folder: Option<&str>, folders: &[FolderMeta]) -> EnvTag {
    if own != EnvTag::None {
        return own;
    }
    let mut at = folder;
    while let Some(path) = at {
        if let Some(c) = folders
            .iter()
            .find(|f| f.path == path)
            .and_then(|f| f.color)
            .filter(|c| *c != EnvTag::None)
        {
            return c;
        }
        at = parent(path);
    }
    EnvTag::None
}

/// Every folder path that exists: declared ones, those named by profiles, and all their ancestors.
pub fn all_paths(profiles: &[ConnectionProfile], folders: &[FolderMeta]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let named = profiles
        .iter()
        .filter_map(|p| p.folder.as_deref())
        .chain(folders.iter().map(|f| f.path.as_str()));
    for path in named {
        let mut acc = String::new();
        for seg in path.split('/') {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(seg);
            out.insert(acc.clone());
        }
    }
    out
}

/// Folder paths for the profile form's folder field, as `query` is typed: paths containing it
/// (ignoring case), those starting with it first, each group alphabetical ignoring case. An empty query offers
/// every path; the path already typed in full is left out.
pub fn matching(paths: &BTreeSet<String>, query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let (mut starts, mut contains) = (Vec::new(), Vec::new());
    for p in paths {
        let lower = p.to_lowercase();
        if lower == q {
            continue;
        }
        if lower.starts_with(&q) {
            starts.push(p.clone());
        } else if lower.contains(&q) {
            contains.push(p.clone());
        }
    }
    // Case-insensitive, like the connection list's folder order.
    for group in [&mut starts, &mut contains] {
        group.sort_by_cached_key(|p| p.to_lowercase());
    }
    starts.append(&mut contains);
    starts
}

/// One line of the connection list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Folder {
        path: String,
        depth: usize,
        /// Profiles in this folder and below.
        count: usize,
        collapsed: bool,
    },
    /// An index into the profile slice.
    Profile { index: usize, depth: usize },
}

/// The list the connection manager draws: root profiles first, then each folder (alphabetical,
/// case-insensitive) with its sub-folders and profiles. Profiles keep their order in `profiles`.
/// Everything under a folder in `collapsed` is left out, the folder row stays.
pub fn rows(
    profiles: &[ConnectionProfile],
    folders: &[FolderMeta],
    collapsed: &BTreeSet<String>,
) -> Vec<Row> {
    let paths = all_paths(profiles, folders);
    let mut out = Vec::new();
    fn walk(
        at: Option<&str>,
        depth: usize,
        profiles: &[ConnectionProfile],
        paths: &BTreeSet<String>,
        collapsed: &BTreeSet<String>,
        out: &mut Vec<Row>,
    ) {
        for (index, p) in profiles.iter().enumerate() {
            if p.folder.as_deref() == at {
                out.push(Row::Profile { index, depth });
            }
        }
        let mut children: Vec<&String> = paths.iter().filter(|p| parent(p) == at).collect();
        children.sort_by_key(|p| leaf(p).to_lowercase());
        for path in children {
            let count = profiles
                .iter()
                .filter(|p| p.folder.as_deref().is_some_and(|f| is_within(f, path)))
                .count();
            let is_collapsed = collapsed.contains(path.as_str());
            out.push(Row::Folder {
                path: path.clone(),
                depth,
                count,
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                walk(Some(path), depth + 1, profiles, paths, collapsed, out);
            }
        }
    }
    // Root profiles come first, then folders: walk(None) pushes in that order too.
    walk(None, 0, profiles, &paths, collapsed, &mut out);
    out
}

/// How the tree lines run beside each row of [`rows`]: for a row at depth `d`, `d` flags saying
/// whether the line of the ancestor at that level goes on below the row (something else in that
/// folder follows).
pub fn tree_guides(rows: &[Row]) -> Vec<Vec<bool>> {
    let depth = |r: &Row| match r {
        Row::Folder { depth, .. } | Row::Profile { depth, .. } => *depth,
    };
    // Walking upwards, `open[level]` is true once a later direct child of that level was seen.
    let mut open: Vec<bool> = Vec::new();
    let mut out: Vec<Vec<bool>> = rows
        .iter()
        .rev()
        .map(|row| {
            let d = depth(row);
            open.resize(d, false);
            let flags = open.clone();
            if let Some(mine) = open.last_mut() {
                *mine = true;
            }
            flags
        })
        .collect();
    out.reverse();
    out
}

/// The connection list while the user searches: every profile whose name, address (or file) or
/// folder contains `query` (case-insensitive), flat, in profile order. Folders are left out: a hit
/// deep in a collapsed folder must still show.
pub fn search(profiles: &[ConnectionProfile], query: &str) -> Vec<Row> {
    let q = query.trim().to_lowercase();
    profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            q.is_empty()
                || [
                    p.name.as_str(),
                    &p.summary(),
                    p.folder.as_deref().unwrap_or(""),
                ]
                .iter()
                .any(|field| field.to_lowercase().contains(&q))
        })
        .map(|(index, _)| Row::Profile { index, depth: 0 })
        .collect()
}

/// Create the folder `path` (all its ancestors exist implicitly). No-op if it exists already.
pub fn add_folder(folders: &mut Vec<FolderMeta>, path: &str) {
    if !folders.iter().any(|f| f.path == path) {
        folders.push(FolderMeta {
            path: path.to_owned(),
            color: None,
        });
    }
}

/// Rename or move the folder `from` (with everything in it) to `to`. Refuses a target that is
/// inside the folder itself or already exists.
pub fn move_folder(
    profiles: &mut [ConnectionProfile],
    folders: &mut [FolderMeta],
    from: &str,
    to: &str,
) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if is_within(to, from) {
        return Err("A folder cannot be moved into itself.".into());
    }
    let paths = all_paths(profiles, folders);
    if paths.contains(to) {
        return Err(format!("A folder named \"{to}\" already exists."));
    }
    // Sub-folders move too, and must still fit.
    let too_deep = paths
        .iter()
        .filter(|p| is_within(p, from))
        .filter_map(|p| rebase(p, from, Some(to)))
        .any(|p| p.split('/').count() > MAX_FOLDER_DEPTH);
    if too_deep {
        return Err(format!(
            "Folders can nest at most {MAX_FOLDER_DEPTH} levels."
        ));
    }
    for p in profiles.iter_mut() {
        if let Some(f) = p.folder.as_deref() {
            p.folder = rebase(f, from, Some(to));
        }
    }
    for f in folders.iter_mut() {
        if let Some(np) = rebase(&f.path, from, Some(to)) {
            f.path = np;
        }
    }
    Ok(())
}

/// Where `path` ends up when the folder `deleted` is removed: the folder itself becomes its parent,
/// anything below it keeps its own sub-path under that parent.
fn lift(path: &str, deleted: &str) -> Option<String> {
    let up = parent(deleted);
    if path == deleted {
        return up.map(str::to_owned);
    }
    let sub = &path[deleted.len() + 1..];
    Some(match up {
        Some(u) => format!("{u}/{sub}"),
        None => sub.to_owned(),
    })
}

/// Delete the folder `path`. Nothing else is lost: its profiles and sub-folders move up to the
/// parent folder (or the root).
pub fn delete_folder(
    profiles: &mut [ConnectionProfile],
    folders: &mut Vec<FolderMeta>,
    path: &str,
) {
    for p in profiles.iter_mut() {
        if let Some(f) = p.folder.as_deref().filter(|f| is_within(f, path)) {
            p.folder = lift(f, path);
        }
    }
    folders.retain(|f| f.path != path);
    for f in folders.iter_mut() {
        if is_within(&f.path, path)
            && let Some(np) = lift(&f.path, path)
        {
            f.path = np;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_matches_put_prefixes_first_and_skip_the_typed_path() {
        let paths: BTreeSet<String> = ["cas", "cas/prod", "Clients", "work/cas-old"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            matching(&paths, ""),
            ["cas", "cas/prod", "Clients", "work/cas-old"]
        );
        assert_eq!(matching(&paths, "CAS"), ["cas/prod", "work/cas-old"]);
        assert_eq!(
            matching(&paths, "c"),
            ["cas", "cas/prod", "Clients", "work/cas-old"]
        );
        assert!(matching(&paths, "zzz").is_empty());
    }

    fn p(name: &str, folder: Option<&str>) -> ConnectionProfile {
        let mut p = ConnectionProfile::new(name);
        p.folder = folder.map(str::to_owned);
        p
    }

    fn names(profiles: &[ConnectionProfile], rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Folder { path, depth, .. } => format!("{}[{path}]", "  ".repeat(*depth)),
                Row::Profile { index, depth } => {
                    format!("{}{}", "  ".repeat(*depth), profiles[*index].name)
                }
            })
            .collect()
    }

    #[test]
    fn paths_are_cleaned_and_bad_ones_explained() {
        assert_eq!(normalize_path(" /Prod // EU /"), Ok(Some("Prod/EU".into())));
        assert_eq!(normalize_path("   "), Ok(None));
        assert!(normalize_path("a/b/c/d/e/f/g/h/i").is_err());
        assert!(normalize_path(&"x".repeat(65)).is_err());
        assert!(normalize_path("a\u{7}b").is_err());
        assert_eq!(
            normalize_path("Prod/Zürich 🌍"),
            Ok(Some("Prod/Zürich 🌍".into()))
        );
    }

    #[test]
    fn search_matches_name_address_or_folder_case_insensitively() {
        let a = p("Billing", Some("Prod/EU"));
        let mut b = p("analytics", None);
        b.host = "reporting.internal".into();
        let c = p("Scratch", None);
        let all = [a, b, c];
        let hits = |q: &str| {
            search(&all, q)
                .into_iter()
                .map(|r| match r {
                    Row::Profile { index, depth: 0 } => index,
                    other => panic!("unexpected row {other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(hits("BILL"), [0]);
        assert_eq!(hits("eu"), [0], "folder path");
        assert_eq!(hits("Reporting"), [1], "host");
        assert_eq!(hits("  "), [0, 1, 2], "blank lists everything");
        assert!(hits("nothing like it").is_empty());
    }

    #[test]
    fn rows_list_root_profiles_then_folders_alphabetically_with_counts() {
        let profiles = [
            p("zeta", Some("Prod/EU")),
            p("loose", None),
            p("alpha", Some("dev")),
            p("beta", Some("Prod")),
        ];
        let folders = [FolderMeta {
            path: "Archive".into(),
            color: None,
        }];
        let r = rows(&profiles, &folders, &BTreeSet::new());
        assert_eq!(
            names(&profiles, &r),
            [
                "loose",
                "[Archive]",
                "[dev]",
                "  alpha",
                "[Prod]",
                "  beta",
                "  [Prod/EU]",
                "    zeta"
            ]
        );
        assert!(
            matches!(&r[4], Row::Folder { count: 2, .. }),
            "Prod holds beta and zeta"
        );
        assert!(
            matches!(&r[1], Row::Folder { count: 0, .. }),
            "an empty folder is listed"
        );
    }

    #[test]
    fn a_collapsed_folder_hides_everything_below_it() {
        let profiles = [p("a", Some("x")), p("b", Some("x/y"))];
        let collapsed = BTreeSet::from(["x".to_owned()]);
        let r = rows(&profiles, &[], &collapsed);
        assert_eq!(names(&profiles, &r), ["[x]"]);
        assert!(matches!(
            &r[0],
            Row::Folder {
                collapsed: true,
                count: 2,
                ..
            }
        ));
    }

    #[test]
    fn colour_comes_from_the_profile_else_the_nearest_folder_above() {
        let folders = [
            FolderMeta {
                path: "Prod".into(),
                color: Some(EnvTag::Prod),
            },
            FolderMeta {
                path: "Prod/EU".into(),
                color: None,
            },
            FolderMeta {
                path: "Prod/Lab".into(),
                color: Some(EnvTag::Dev),
            },
        ];
        assert_eq!(
            effective_color(EnvTag::None, Some("Prod/EU"), &folders),
            EnvTag::Prod
        );
        assert_eq!(
            effective_color(EnvTag::None, Some("Prod/Lab"), &folders),
            EnvTag::Dev
        );
        assert_eq!(
            effective_color(EnvTag::Staging, Some("Prod/EU"), &folders),
            EnvTag::Staging
        );
        assert_eq!(effective_color(EnvTag::None, None, &folders), EnvTag::None);
        assert_eq!(
            effective_color(EnvTag::None, Some("Other"), &folders),
            EnvTag::None
        );
    }

    #[test]
    fn renaming_a_folder_moves_its_profiles_and_sub_folders() {
        let mut profiles = vec![
            p("a", Some("Prod")),
            p("b", Some("Prod/EU")),
            p("c", Some("Production")),
        ];
        let mut folders = vec![FolderMeta {
            path: "Prod/EU".into(),
            color: Some(EnvTag::Prod),
        }];
        move_folder(&mut profiles, &mut folders, "Prod", "Live").unwrap();
        assert_eq!(profiles[0].folder.as_deref(), Some("Live"));
        assert_eq!(profiles[1].folder.as_deref(), Some("Live/EU"));
        assert_eq!(
            profiles[2].folder.as_deref(),
            Some("Production"),
            "a longer name is not inside"
        );
        assert_eq!(folders[0].path, "Live/EU");
    }

    #[test]
    fn moving_a_folder_into_itself_or_onto_an_existing_one_is_refused() {
        let mut profiles = vec![p("a", Some("x")), p("b", Some("y"))];
        let mut folders = Vec::new();
        assert!(move_folder(&mut profiles, &mut folders, "x", "x/inner").is_err());
        assert!(move_folder(&mut profiles, &mut folders, "x", "y").is_err());
        assert_eq!(profiles[0].folder.as_deref(), Some("x"), "nothing changed");
    }

    #[test]
    fn deleting_a_folder_keeps_every_profile_and_moves_contents_up() {
        let mut profiles = vec![
            p("a", Some("Prod")),
            p("b", Some("Prod/EU")),
            p("c", Some("Prod/EU/West")),
            p("d", Some("Other")),
        ];
        let mut folders = vec![FolderMeta {
            path: "Prod/EU".into(),
            color: Some(EnvTag::Prod),
        }];
        delete_folder(&mut profiles, &mut folders, "Prod/EU");
        assert_eq!(profiles[0].folder.as_deref(), Some("Prod"));
        assert_eq!(
            profiles[1].folder.as_deref(),
            Some("Prod"),
            "moved up one level"
        );
        assert_eq!(profiles[2].folder.as_deref(), Some("Prod/West"));
        assert_eq!(profiles[3].folder.as_deref(), Some("Other"));
        assert!(folders.is_empty());

        delete_folder(&mut profiles, &mut folders, "Prod");
        assert_eq!(
            profiles[0].folder, None,
            "a top-level folder's profiles go to the root"
        );
        assert_eq!(profiles[2].folder.as_deref(), Some("West"));
        assert_eq!(profiles.len(), 4);
    }

    #[test]
    fn rebase_only_touches_paths_inside_the_folder() {
        assert_eq!(rebase("a/b", "a", Some("z")), Some("z/b".into()));
        assert_eq!(rebase("ab", "a", Some("z")), Some("ab".into()));
        assert_eq!(rebase("a", "a", None), None);
        assert_eq!(rebase("a/b", "a", None), Some("b".into()));
    }

    #[test]
    fn tree_lines_run_on_only_while_the_folder_has_more_below() {
        let p = |depth| Row::Profile { index: 0, depth };
        let f = |depth| Row::Folder {
            path: "x".into(),
            depth,
            count: 0,
            collapsed: false,
        };
        // a { one, b { two }, c {} }, d { three }
        let tree = [f(0), p(1), f(1), p(2), f(1), f(0), p(1)];
        let (t, o) = (true, false);
        assert_eq!(
            tree_guides(&tree),
            [
                vec![],
                vec![t],
                vec![t],
                vec![t, o],
                vec![o],
                vec![],
                vec![o]
            ]
        );
    }

    #[test]
    fn a_folder_cannot_be_moved_so_deep_that_its_subfolders_no_longer_fit() {
        let mut folders = Vec::new();
        add_folder(&mut folders, "a/b");
        add_folder(&mut folders, "1/2/3/4/5/6/7");
        assert!(move_folder(&mut [], &mut folders, "a", "1/2/3/4/5/6/7/a").is_err());
        assert!(move_folder(&mut [], &mut folders, "a", "1/2/3/4/5/6/a").is_ok());
    }
}
