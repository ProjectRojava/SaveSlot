//! Where the other tools keep their connections. Looks at names only and opens nothing.

use std::fs;
use std::path::{Path, PathBuf};

use saveslot_core::foreign::Tool;

/// A file with connections of another tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignFile {
    pub tool: Tool,
    /// Tells it from the other files of the same tool: a project or a version. Can be empty.
    pub label: String,
    pub path: PathBuf,
}

/// The folders to look in.
#[derive(Debug, Clone)]
pub struct ForeignRoots {
    pub home: PathBuf,
    pub config: PathBuf,
    /// Where DBeaver makes its folder.
    pub data: PathBuf,
}

impl ForeignRoots {
    pub fn system() -> Option<Self> {
        let dirs = directories::BaseDirs::new()?;
        let home = dirs.home_dir().to_owned();
        Some(Self {
            config: dirs.config_dir().to_owned(),
            // Not in `Application Support`, where other programs have theirs.
            data: if cfg!(target_os = "macos") {
                home.join("Library")
            } else {
                dirs.data_dir().to_owned()
            },
            home,
        })
    }
}

/// The files that are there: DBeaver's, then DataGrip's, then Beekeeper Studio's.
pub fn find_foreign(roots: &ForeignRoots) -> Vec<ForeignFile> {
    let mut found = Vec::new();
    let more = |flatpak: &str, own: &str, snap: &str, in_snap: &str| {
        let folders = [
            roots.home.join(".var/app").join(flatpak).join(own),
            roots
                .home
                .join("snap")
                .join(snap)
                .join("current")
                .join(in_snap),
        ];
        folders.into_iter().filter(|_| cfg!(target_os = "linux"))
    };

    let flatpak = "io.dbeaver.DBeaverCommunity";
    let snap = more(flatpak, "data", "dbeaver-ce", ".local/share");
    for data in std::iter::once(roots.data.clone()).chain(snap) {
        dbeaver(&data, &mut found);
    }
    let snap = more("com.jetbrains.DataGrip", "config", "datagrip", ".config");
    for config in std::iter::once(roots.config.clone()).chain(snap) {
        datagrip(&config, &mut found);
    }
    let flatpak = "io.beekeeperstudio.Studio";
    let snap = more(flatpak, "config", "beekeeper-studio", ".config");
    for config in std::iter::once(roots.config.clone()).chain(snap) {
        add(
            Tool::BeekeeperStudio,
            "",
            config.join("beekeeper-studio/app.db"),
            &mut found,
        );
    }
    found
}

fn add(tool: Tool, label: &str, path: PathBuf, found: &mut Vec<ForeignFile>) {
    if path.is_file() {
        found.push(ForeignFile {
            tool,
            label: label.to_owned(),
            path,
        });
    }
}

/// The names in `folder`, sorted. None when it is not there.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn dbeaver(data: &Path, found: &mut Vec<ForeignFile>) {
    let workspace = data.join("DBeaverData/workspace6");
    for project in names(&workspace) {
        let folder = workspace.join(&project).join(".dbeaver");
        for name in names(&folder) {
            if name.starts_with("data-sources") && name.ends_with(".json") {
                add(Tool::DBeaver, &project, folder.join(name), found);
            }
        }
    }
}

fn datagrip(config: &Path, found: &mut Vec<ForeignFile>) {
    let all = config.join("JetBrains");
    let newest = names(&all)
        .into_iter()
        .filter_map(|name| {
            let version = name.strip_prefix("DataGrip")?;
            let parts: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
            Some((parts.ok()?, version.to_owned(), all.join(&name)))
        })
        .max();
    let Some((_, version, folder)) = newest else {
        return;
    };
    let global = folder.join("options/dataSources.xml");
    add(Tool::DataGrip, &version, global, found);
    for project in names(&folder.join("projects")) {
        let path = folder
            .join("projects")
            .join(&project)
            .join(".idea/dataSources.xml");
        add(Tool::DataGrip, &project, path, found);
    }
}
