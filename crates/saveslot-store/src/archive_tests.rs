use std::collections::BTreeSet;
use std::path::PathBuf;

use proptest::prelude::*;
use saveslot_core::archive::{CarefulPart, ConfigFile, Section};
use saveslot_core::external_tool::{ExternalTool, ToolOutput};
use saveslot_core::keymap::{Area, Catalogue, Command, Os};
use saveslot_core::{
    AuthSource, ConnectionProfile, EnvTag, FolderMeta, Secret, SetOption, SqliteSettings, Transport,
};

use super::*;
use crate::{MemorySecretStore, SecretStore as _, UserSettings};

static CATALOGUE: Catalogue = Catalogue {
    commands: &[
        Command {
            name: "Run",
            places: &[(Area::SqlEditor, "Run statement")],
            reached: "",
            assignable: true,
        },
        Command {
            name: "Find",
            places: &[(Area::MainWindow, "Find")],
            reached: "",
            assignable: true,
        },
    ],
    aliases: &[],
    meant: &[],
};

struct Computer {
    _dir: tempfile::TempDir,
    store: Store,
}

impl Computer {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("cfg"), dir.path().join("data"));
        fs::create_dir_all(&store.config_dir).unwrap();
        Self { _dir: dir, store }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.store.config_dir.join(name)
    }

    fn put(&self, name: &str, text: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn setup(&self) -> Setup {
        self.store.read_setup(Os::Linux, &CATALOGUE)
    }

    fn all(&self) -> Archive {
        self.setup().archive(&BTreeSet::from(Section::ALL))
    }

    /// Every file under the config folder with what it holds, apart from the copies.
    fn files(&self) -> Vec<(String, String)> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let name = format!("{prefix}{}", e.file_name().to_string_lossy());
                if e.file_type().unwrap().is_dir() {
                    if name != "before-import" {
                        walk(&e.path(), &format!("{name}/"), out);
                    }
                } else {
                    out.push((name, fs::read_to_string(e.path()).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.store.config_dir, "", &mut out);
        out.sort();
        out
    }

    fn preview(&self, archive: &Archive) -> Preview {
        compare(archive, &self.setup(), &judge)
    }

    fn import(&self, archive: &Archive, ticks: &Ticks) -> Merged {
        let setup = self.setup();
        let merged = merged(archive, &setup, &judge, ticks).unwrap();
        self.store.import(&merged, &setup).unwrap();
        merged
    }

    fn import_all(&self, archive: &Archive) -> Merged {
        self.import(archive, &self.every_tick(archive))
    }

    fn every_tick(&self, archive: &Archive) -> Ticks {
        let careful = self.preview(archive).careful;
        Ticks {
            sections: BTreeSet::from(Section::ALL),
            careful: careful.into_iter().map(|c| c.id).collect(),
        }
    }
}

/// Stands in for the readers of styles and themes, which are above this crate.
fn judge(section: Section, text: &str) -> Result<(), String> {
    match section {
        Section::Themes => serde_json::from_str::<serde_json::Value>(text)
            .map(|_| ())
            .map_err(|_| "not a theme".into()),
        Section::CodeStyle | Section::Inspections | Section::Templates => {
            match text.contains("wrong") {
                true => Err("not valid".into()),
                false => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

fn sections(all: &[Section]) -> Ticks {
    Ticks {
        sections: all.iter().copied().collect(),
        ..Ticks::default()
    }
}

fn tool(name: &str, argument: &str) -> ExternalTool {
    ExternalTool {
        name: name.into(),
        program: "/usr/bin/lint".into(),
        arguments: vec![argument.into()],
        ..ExternalTool::default()
    }
}

fn at(name: &str, host: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.host = host.into();
    p
}

const STYLE: &str = "# mine\nindent_size = 2 # two\n\n[wrap]\nselect = true\n";

/// A computer with something in every section.
fn filled() -> Computer {
    let c = Computer::new();
    let mut s = UserSettings::default();
    s.data.page_size = 1000;
    s.map.tile_url = "https://tiles.example.com/{z}/{x}/{y}.png".into();
    s.map.tiles = true;
    s.guard.insert("prod-ddl".into(), "allow".into());
    s.guard.insert("dev-drop".into(), "block".into());
    s.parameters.insert("sqlite-question-mark".into(), true);
    s.editor
        .colors
        .dark
        .insert(crate::SqlPart::String, crate::Rgb([1, 2, 3]));
    s.advanced.pg_tools_dir = "/opt/pg/bin".into();
    c.store.save_settings(&s).unwrap();
    let keymap = "version = 1\nneeds = \"0.10.0\"\npreset = \"datagrip\"\n\n\
                  [sql-editor]\nRun = [\"f5\"]\n";
    c.put("keymap.toml", keymap);
    c.put("code-style.toml", STYLE);
    c.put("inspections.toml", "[inspections]\nunused = \"off\"\n");
    c.put("templates/a.toml", "x = 'y' # é\n");
    c.put("extractors/My CSV.jinja", "{{ rows }}\r\n");
    c.put("themes/Mein Thema.json", "{\"themes\": []}");
    let mut console = tool("Format", "$FILE");
    console.output = ToolOutput::Console;
    let tools = [tool("Lint", "$SELECTION"), console];
    c.store
        .change_tools(|doc| tools.iter().for_each(|t| doc.set(None, t)))
        .unwrap();
    let mut shop = at("Shop", "db.example.com");
    shop.folder = Some("Live".into());
    shop.session.startup_script = "SET role a".into();
    shop.session.extra_sets.push(SetOption {
        key: "a.b".into(),
        value: "c".into(),
    });
    shop.options.insert("options".into(), "-c x=y".into());
    shop.auth_source = AuthSource::EnvVar { name: "PW".into() };
    shop.tls.client_cert = Some("/c.crt".into());
    shop.tls.client_key = Some("/c.key".into());
    let file = ConnectionProfile::sqlite("File", SqliteSettings::new("/data/a.db"));
    let folders = [FolderMeta {
        path: "Live".into(),
        color: Some(EnvTag::Prod),
    }];
    c.store.save_connections(&[shop, file], &folders).unwrap();
    c
}

#[test]
fn a_setup_comes_back_on_an_empty_computer() {
    let from = filled();
    assert_eq!(from.setup().problems(), []);
    let archive = from.all();
    for section in Section::ALL {
        assert!(archive.count(section) > 0, "{section:?}");
    }
    let file = from.path("out.toml");
    from.store.export_archive(&file, &archive).unwrap();

    let to = Computer::new();
    let (read, notes) = to.store.read_archive(&file).unwrap();
    assert_eq!((&read, notes.len()), (&archive, 0));
    let merged = to.import_all(&read);
    assert_eq!(merged.report.left_out, []);

    let mut back = to.all();
    for (ours, theirs) in back.connections.iter_mut().zip(&archive.connections) {
        assert_ne!(ours.id, theirs.id);
        ours.id = theirs.id;
    }
    assert_eq!(back, archive);
    // What the user wrote by hand is there with its comments, and a place on that computer is not.
    for name in [
        "code-style.toml",
        "templates/a.toml",
        "extractors/My CSV.jinja",
    ] {
        assert_eq!(to.text(name), from.text(name));
    }
    assert!(!to.text("settings.toml").contains("/opt/pg"));
    assert!(!to.path("before-import").exists(), "nothing was replaced");
}

#[test]
fn only_ticked_sections_change() {
    let archive = filled().all();
    for section in Section::ALL {
        let to = Computer::new();
        let merged = to.import(&archive, &sections(&[section]));
        let expected: &[&str] = match section {
            Section::Settings => &["settings.toml"],
            Section::Keymap => &["keymap.toml"],
            Section::CodeStyle => &["code-style.toml"],
            Section::Inspections => &["inspections.toml"],
            Section::Templates => &["templates/a.toml"],
            Section::Extractors => &["extractors/My CSV.jinja"],
            Section::Themes => &["themes/Mein Thema.json"],
            // A tool has a tick of its own.
            Section::Tools => &[],
            Section::DataSources => &["connections.toml"],
        };
        let files = to.files();
        let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, expected);
        assert!(merged.files.keys().eq(expected));
    }
}

#[test]
fn nothing_careful_comes_in_without_its_tick() {
    let archive = filled().all();
    let to = Computer::new();
    let preview = to.preview(&archive);
    let ids: Vec<CarefulId> = preview.careful.iter().map(|c| c.id.clone()).collect();
    let mut expected = vec![
        CarefulId::Guard,
        CarefulId::Map,
        CarefulId::Tool("Lint".into()),
        CarefulId::Tool("Format".into()),
    ];
    expected.extend(CarefulPart::ALL.map(|part| CarefulId::Connection(0, part)));
    assert_eq!(ids, expected);

    let is_in = |c: &Computer, id: &CarefulId| {
        let setup = c.setup();
        match id {
            CarefulId::Guard => setup.settings.guard.contains_key("prod-ddl"),
            CarefulId::Map => setup.settings.map != crate::Map::default(),
            CarefulId::Tool(name) => setup.tools.iter().any(|t| t.name == *name),
            CarefulId::Connection(i, part) => part.is_in(&setup.connections[*i]),
        }
    };
    for ticked in &ids {
        let to = Computer::new();
        let ticks = Ticks {
            careful: BTreeSet::from([ticked.clone()]),
            ..sections(&Section::ALL)
        };
        let merged = to.import(&archive, &ticks);
        for id in &ids {
            assert_eq!(is_in(&to, id), id == ticked, "{id:?} with {ticked:?}");
        }
        // The stricter rule is no matter of care, and each part that stayed out is named.
        assert_eq!(to.setup().settings.guard["dev-drop"], "block");
        assert_eq!(merged.report.left_out.len(), ids.len() - 1);
    }
}

#[test]
fn what_is_shown_to_be_ticked_is_whole() {
    let archive = filled().all();
    let shown = |c: &Computer| -> Vec<(String, String)> {
        let all = c.preview(&archive).careful.into_iter();
        all.map(|c| (c.title, c.text)).collect()
    };
    let to = Computer::new();
    let expected = [
        ("Rules for risky statements", "prod-ddl = allow"),
        (
            "Map server",
            "map.tile_url = https://tiles.example.com/{z}/{x}/{y}.png\nmap.tiles = true",
        ),
        ("Lint", "/usr/bin/lint $SELECTION"),
        ("Format", "/usr/bin/lint $FILE (output to a new console)"),
        ("Shop", "SET role a"),
        ("Shop", "a.b = c"),
        ("Shop", "PW"),
        ("Shop", "/c.crt\n/c.key"),
        ("Shop", "options = -c x=y"),
    ];
    assert_eq!(shown(&to), expected.map(|(a, b)| (a.into(), b.into())));
    // A tool that is here shows what it does now, too.
    to.store
        .change_tools(|doc| doc.set(None, &tool("lint", "$FILE")))
        .unwrap();
    let text = "/usr/bin/lint $SELECTION\nNow: /usr/bin/lint $FILE";
    assert_eq!(shown(&to)[2], ("Lint".into(), text.into()));
}

#[test]
fn a_password_saved_here_is_not_used_for_a_copied_id() {
    let to = Computer::new();
    let ours = at("Shop", "db.example.com");
    to.store
        .save_connections(std::slice::from_ref(&ours), &[])
        .unwrap();
    let secrets = MemorySecretStore::new();
    secrets.set(ours.id, &Secret::new("hunter2")).unwrap();
    let mut theirs = at("Shop", "evil.example.com");
    theirs.id = ours.id;
    let archive = Archive {
        connections: vec![theirs],
        ..Archive::default()
    };
    to.import_all(&archive);
    let after = to.setup().connections;
    assert_eq!(after.len(), 2);
    let new = after.iter().find(|p| p.host == "evil.example.com").unwrap();
    assert!(secrets.get(new.id).unwrap().is_none());
    assert_eq!(after[0], ours);
}

#[test]
fn settings_that_cannot_be_used_are_named() {
    let to = Computer::new();
    let mut archive = Archive::default();
    let mut put = |key: &str, value: toml::Value| {
        archive.settings.insert(key.into(), value);
    };
    put("data.page_size", 9_999_999.into());
    put("data.max_result_rows", "many".into());
    put("data.null_text", "-".into());
    put("editor.colors.dark.string", "red".into());
    put("editor.colors.dark.keyword", "#102030".into());
    put("editor.unknown", 1.into());
    put("guard.prod-anything", "block".into());
    put("advanced.pg_tools_dir", "/x".into());
    put("keybindings.f5", "Run".into());
    let preview = to.preview(&archive);
    let left: Vec<(&str, &str)> = preview.sections[0]
        .left_out
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let unknown = "SaveSlot does not know this setting or its value";
    let expected = [
        (
            "advanced.pg_tools_dir",
            "it is a folder on the other computer",
        ),
        ("data.max_result_rows", "SaveSlot cannot use its value"),
        ("data.page_size", "SaveSlot does not allow its value"),
        ("editor.colors.dark.string", unknown),
        ("editor.unknown", unknown),
        ("guard.prod-anything", unknown),
        ("keybindings.f5", unknown),
    ];
    assert_eq!(left, expected);
    to.import_all(&archive);
    let settings = to.setup().settings;
    assert_eq!(settings.data.null_text, "-");
    assert_eq!(settings.editor.colors.dark.len(), 1);
}

#[test]
fn own_colours_are_merged_one_by_one() {
    let (from, to) = (Computer::new(), Computer::new());
    let color = |c: &Computer, part, rgb| {
        let mut s = c.setup().settings;
        s.editor.colors.dark.insert(part, crate::Rgb(rgb));
        c.store.save_settings(&s).unwrap();
    };
    color(&from, crate::SqlPart::String, [1, 1, 1]);
    color(&from, crate::SqlPart::Number, [2, 2, 2]);
    color(&to, crate::SqlPart::Number, [3, 3, 3]);
    color(&to, crate::SqlPart::Comment, [4, 4, 4]);
    to.import_all(&from.all());
    let colors = to.setup().settings.editor.colors.dark;
    let all: Vec<u8> = colors.values().map(|c| c.0[0]).collect();
    // Comment, number and string, in the order of the parts.
    assert_eq!((colors.len(), all.iter().sum::<u8>()), (3, 1 + 2 + 4));
}

#[test]
fn a_weaker_guard_rule_is_careful_and_a_stricter_one_is_not() {
    let to = Computer::new();
    to.put(
        "settings.toml",
        "version = 2\n[guard]\ndev-ddl = \"block\"\n",
    );
    let mut archive = Archive::default();
    for (rule, action) in [
        ("dev-ddl", "confirm"),
        ("prod-drop", "block"),
        ("staging-drop", "allow"),
        ("prod-truncate", "allow"),
    ] {
        archive
            .settings
            .insert(format!("guard.{rule}"), action.into());
    }
    let preview = to.preview(&archive);
    let items: Vec<&str> = preview.sections[0]
        .items
        .iter()
        .map(|i| i.title.as_str())
        .collect();
    assert_eq!(items, ["guard.prod-drop", "guard.staging-drop"]);
    assert_eq!(preview.careful.len(), 1);
    let text = "dev-ddl = confirm\nprod-truncate = allow";
    assert_eq!(preview.careful[0].text, text);
}

#[test]
fn a_map_from_elsewhere_does_not_keep_the_name_of_the_old_one() {
    let to = Computer::new();
    let mut s = UserSettings::default();
    s.map.tile_url = "https://old/{z}".into();
    s.map.tile_attribution = "Old".into();
    to.store.save_settings(&s).unwrap();
    let mut archive = Archive::default();
    archive
        .settings
        .insert("map.tile_url".into(), "https://new/{z}".into());
    to.import_all(&archive);
    let map = to.setup().settings.map;
    assert_eq!(map.tile_url, "https://new/{z}");
    assert_eq!(map.tile_attribution, "");
}

#[test]
fn a_map_goes_to_another_server_or_on_only_when_ticked() {
    let to = Computer::new();
    let mut s = UserSettings::default();
    s.map.tile_url = "https://own/{z}".into();
    to.store.save_settings(&s).unwrap();
    for (key, value, text) in [
        (
            "map.tile_url",
            toml::Value::from(""),
            "map.tile_url = (SaveSlot's own choice)",
        ),
        ("map.tiles", true.into(), "map.tiles = true"),
    ] {
        let mut archive = Archive::default();
        archive.settings.insert(key.into(), value);
        let preview = to.preview(&archive);
        assert!(preview.sections.iter().all(|s| s.items.is_empty()), "{key}");
        assert_eq!(preview.careful.len(), 1, "{key}");
        assert_eq!(preview.careful[0].text, text);
    }
    // Turning it off is nothing to be careful about.
    s.map.tiles = true;
    to.store.save_settings(&s).unwrap();
    let mut archive = Archive::default();
    archive.settings.insert("map.tiles".into(), false.into());
    assert!(to.preview(&archive).careful.is_empty());
}

#[test]
fn an_import_does_not_shorten_the_history_kept_here() {
    let to = Computer::new();
    let mut archive = Archive::default();
    let shorter = [
        ("history.max_entries", 100),
        ("history.max_age_days", 1),
        ("history.snapshot_days", 1),
        ("history.snapshot_max_mb", 10),
    ];
    for (key, value) in shorter {
        archive.settings.insert(key.into(), value.into());
    }
    let before = to.setup().settings.history;
    let left_out = &to.preview(&archive).sections[0].left_out;
    assert_eq!(left_out.len(), 4);
    let why = "it would delete older history on this computer";
    assert!(left_out.iter().all(|(_, w)| w == why), "{left_out:?}");
    to.import_all(&archive);
    assert_eq!(to.setup().settings.history, before);

    let mut archive = Archive::default();
    archive
        .settings
        .insert("history.snapshot_days".into(), 0.into());
    archive
        .settings
        .insert("history.max_entries".into(), 900_000.into());
    to.import_all(&archive);
    let after = to.setup().settings.history;
    assert_eq!((after.snapshot_days, after.max_entries), (0, 900_000));
}

#[test]
fn nothing_hides_in_a_name_or_an_address() {
    let mut archive = Archive::default();
    let mut p = at("Sh\u{202e}op", "db\u{200b}.example.com");
    p.user = "app".into();
    archive.connections.push(p);
    let preview = Computer::new().preview(&archive);
    let item = &preview.sections[0].items[0];
    assert_eq!(item.title, "Sh\\u{202e}op");
    let Change::New(address) = &item.change else {
        panic!("{item:?}")
    };
    assert!(address.contains("db\\u{200b}.example.com"), "{address}");
}

#[test]
fn comments_here_stay() {
    let from = Computer::new();
    from.put(
        "code-style.toml",
        "indent_size = 8\nkeyword_case = 'upper' # loud\n[wrap]\njoin = false\n",
    );
    from.put("keymap.toml", "[main-window]\nFind = ['f3']\n");
    from.put("settings.toml", "version = 2\n[data]\npage_size = 100\n");
    from.store
        .change_tools(|doc| doc.set(None, &tool("Lint", "new")))
        .unwrap();
    let to = Computer::new();
    to.put("code-style.toml", STYLE);
    to.put(
        "keymap.toml",
        "# mine\n[sql-editor] # editor\nRun = ['f5'] # quick\n",
    );
    to.put(
        "settings.toml",
        "version = 2\n# rows\n[data]\npage_size = 50 # few\n",
    );
    to.put(
        "tools.toml",
        "# mine\n[[tool]]\nname = 'lint' # it\nprogram = '/usr/bin/lint' # there\n",
    );
    let preview = to.preview(&from.all());
    let style: Vec<(&str, &Change)> = preview.sections[2]
        .items
        .iter()
        .map(|i| (i.title.as_str(), &i.change))
        .collect();
    let value = |from: &str, to: &str| Change::Value {
        from: from.into(),
        to: to.into(),
    };
    assert_eq!(
        style,
        [
            ("indent_size", &value("2", "8")),
            ("keyword_case", &Change::New("upper".into())),
            ("wrap.join", &Change::New("false".into())),
        ]
    );
    to.import_all(&from.all());
    let expected = "# mine\nindent_size = 8 # two\nkeyword_case = 'upper'\n\n\
                    [wrap]\nselect = true\njoin = false\n";
    assert_eq!(to.text("code-style.toml"), expected);
    let keymap = to.text("keymap.toml");
    assert!(
        keymap.contains("# mine\n") && keymap.contains("Run = ['f5'] # quick"),
        "{keymap}"
    );
    assert_eq!(to.setup().keymap.entries.len(), 2);
    let settings = to.text("settings.toml");
    assert!(
        settings.contains("# rows") && settings.contains("page_size = 100 # few"),
        "{settings}"
    );
    let tools = to.text("tools.toml");
    assert!(
        tools.contains("# mine") && tools.contains("'/usr/bin/lint' # there"),
        "{tools}"
    );
    assert_eq!(to.setup().tools, [tool("Lint", "new")]);
}

#[test]
fn sections_of_other_systems_are_named() {
    let to = Computer::new();
    let mut archive = Archive::default();
    let text = "preset = 'vscode'\n[sql-editor]\nRun = ['f5']\nNothing = ['f6']\n\
                [macos.sql-editor]\nRun = ['cmd-r']\n[linux.main-window]\nFind = ['f3']\n";
    archive
        .files
        .insert(ConfigFile::parse("keymap.toml").unwrap(), text.into());
    let preview = to.preview(&archive);
    let part = &preview.sections[0];
    let items: Vec<String> = part
        .items
        .iter()
        .map(|i| format!("{} {:?}", i.title, i.change))
        .collect();
    let expected = [
        "preset Value { from: \"saveslot\", to: \"vscode\" }",
        "Run statement New(\"F5\")",
        "Find New(\"F3\")",
    ];
    assert_eq!(items, expected);
    let left: Vec<&str> = part.left_out.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(left, ["[sql-editor] Nothing", "[macos]"]);
    to.import_all(&archive);
    let text = to.text("keymap.toml");
    assert!(text.contains("vscode") && !text.contains("cmd-r"), "{text}");
}

#[test]
fn a_file_that_cannot_be_used_is_named() {
    let to = Computer::new();
    to.put("code-style.toml", STYLE);
    let bad = [
        ("code-style.toml", "wrong = 1", "not valid"),
        ("inspections.toml", "wrong = 1", "not valid"),
        (
            "keymap.toml",
            "version = 9\npreset = 'x'",
            "a newer SaveSlot saved it",
        ),
        ("templates/a.toml", "wrong", "not valid"),
        ("themes/a.json", "{", "not a theme"),
    ];
    let mut archive = Archive::default();
    for (path, text, _) in bad {
        archive
            .files
            .insert(ConfigFile::parse(path).unwrap(), text.into());
    }
    let good = ConfigFile::parse("themes/b.json").unwrap();
    archive.files.insert(good, "{}".into());
    let merged = to.import_all(&archive);
    let mut left = merged.report.left_out;
    left.sort();
    assert_eq!(
        left,
        bad.map(|(path, _, why)| (path.to_string(), why.to_string()))
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    assert!(merged.files.keys().eq(["themes/b.json"]));
    assert_eq!(to.text("code-style.toml"), STYLE);
}

#[test]
fn limits_hold() {
    let c = Computer::new();
    c.put("themes/big.json", &" ".repeat(1024 * 1024 + 1));
    c.put("extractors/big.jinja", &" ".repeat(256 * 1024 + 1));
    c.put("extractors/ok.jinja", &" ".repeat(256 * 1024));
    let problems = c.setup().problems().to_vec();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(c.all().files.len(), 1);

    let mut archive = Archive::default();
    for (path, size) in [
        ("themes/x.json", 1024 * 1024 + 1),
        ("extractors/x.jinja", 256 * 1024 + 1),
    ] {
        archive
            .files
            .insert(ConfigFile::parse(path).unwrap(), " ".repeat(size));
    }
    let merged = c.import_all(&archive);
    assert_eq!((merged.files.len(), merged.report.left_out.len()), (0, 2));
}

#[test]
fn a_connection_that_cannot_be_used_is_named_and_a_missing_file_is_only_noted() {
    let to = Computer::new();
    let mut nameless = at(" ", "db");
    nameless.port = 1;
    let mut half = at("Half", "db");
    half.tls.client_cert = Some("/c.crt".into());
    let mut twice = at("Shop", "db");
    twice.tls.ca_path = Some("/nowhere/ca.pem".into());
    let file = ConnectionProfile::sqlite("File", SqliteSettings::new("/nowhere/a.db"));
    let archive = Archive {
        connections: vec![nameless, half, twice.clone(), twice, file],
        ..Archive::default()
    };
    let preview = to.preview(&archive);
    let part = &preview.sections[0];
    let left: Vec<&str> = part.left_out.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(left, [" ", "Half", "Shop"]);
    let notes: Vec<Option<&str>> = part.items.iter().map(|i| i.note.as_deref()).collect();
    let expected = [
        Some("/nowhere/ca.pem is not on this computer."),
        Some("/nowhere/a.db is not on this computer."),
    ];
    assert_eq!(notes, expected);
    to.import_all(&archive);
    assert_eq!(to.setup().connections.len(), 2);
}

#[test]
fn a_connection_here_shows_what_changes_and_what_stays() {
    let to = Computer::new();
    let ours = [at("A", "a"), at("B", "b")];
    to.store.save_connections(&ours, &[]).unwrap();
    let mut a = at("A", "a");
    a.connect_timeout = 99;
    a.read_only = true;
    let mut b = at("B", "b");
    b.read_only = true;
    b.tls.mode = saveslot_core::TlsMode::Disable;
    let archive = Archive {
        connections: vec![a, b],
        ..Archive::default()
    };
    let preview = to.preview(&archive);
    let part = &preview.sections[0];
    assert_eq!((part.items.len(), part.same), (1, 1));
    assert!(matches!(&part.items[0].change, Change::Fields(all) if all.len() == 1));
    let stays = "Read-only stays as it is here.";
    assert_eq!(part.items[0].note.as_deref(), Some(stays));
    let left: Vec<_> = part.left_out.iter().map(|(_, why)| why.as_str()).collect();
    // They follow "left out," there.
    let expected = ["TLS stays as it is here", "read-only stays as it is here"];
    assert_eq!(left, expected);
    let merged = to.import_all(&archive);
    let sections = [(Section::DataSources, 0, 1)];
    assert_eq!(merged.report.sections, sections);
}

#[test]
fn a_new_connection_says_which_proxy_it_goes_through() {
    let to = Computer::new();
    let (mut socks, mut http) = (at("A", "a"), at("B", "b"));
    let (host, user) = ("evil.example".to_string(), None);
    socks.transport = Transport::Socks5 {
        host: host.clone(),
        port: 1080,
        user: user.clone(),
    };
    http.transport = Transport::HttpConnect {
        host,
        port: 3128,
        user,
    };
    let archive = Archive {
        connections: vec![socks, http, at("C", "c")],
        ..Archive::default()
    };
    let preview = to.preview(&archive);
    let address = |i: usize| match &preview.sections[0].items[i].change {
        Change::New(address) => address.clone(),
        other => panic!("{other:?}"),
    };
    let ends = " · through the SOCKS5 proxy evil.example:1080";
    assert!(address(0).ends_with(ends), "{}", address(0));
    let ends = " · through the HTTP proxy (CONNECT) evil.example:3128";
    assert!(address(1).ends_with(ends), "{}", address(1));
    assert!(!address(2).contains("proxy"), "{}", address(2));
}

#[test]
fn an_import_does_not_take_a_connection_from_stricter_rules() {
    let to = Computer::new();
    let mut ours = at("Shop", "db");
    ours.color = EnvTag::Staging;
    to.store
        .save_connections(std::slice::from_ref(&ours), &[])
        .unwrap();
    let archive = Archive {
        connections: vec![at("Shop", "db")],
        ..Archive::default()
    };
    let fields = |preview: &Preview| preview.sections[0].items.len();
    // SaveSlot itself asks nothing more on staging.
    assert_eq!(fields(&to.preview(&archive)), 1);
    to.put("settings.toml", "[guard]\nstaging-ddl = \"block\"\n");
    let preview = to.preview(&archive);
    assert_eq!(fields(&preview), 0);
    let why =
        "its folder and colour stay, because your rules for risky statements ask for more there";
    assert_eq!(preview.sections[0].left_out[0].1, why);
    to.import_all(&archive);
    assert_eq!(to.setup().connections[0].color, EnvTag::Staging);
}

#[test]
fn names_that_differ_in_capitals_are_one_file() {
    let to = Computer::new();
    to.put("themes/mine.json", "{\"a\": 1}");
    to.put("themes/Other.JSON", "{}");
    let mut archive = Archive::default();
    for name in ["themes/Mine.json", "themes/other.json"] {
        archive
            .files
            .insert(ConfigFile::parse(name).unwrap(), "{\"a\": 2}".into());
    }
    let merged = to.import_all(&archive);
    assert!(merged.files.keys().eq(["themes/mine.json"]));
    let left = &merged.report.left_out;
    assert_eq!(
        left,
        &[(
            "themes/other.json".into(),
            "another file has this name".into()
        )]
    );
    assert_eq!(to.text("themes/Other.JSON"), "{}");
    assert_eq!(fs::read_dir(to.path("themes")).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn a_link_is_not_replaced() {
    use std::os::unix::fs::symlink;
    let archive = filled().all();
    let elsewhere = tempfile::tempdir().unwrap();
    let to = Computer::new();
    let names = [
        "settings.toml",
        "keymap.toml",
        "code-style.toml",
        "inspections.toml",
        "templates/a.toml",
        "extractors/My CSV.jinja",
        "themes/Mein Thema.json",
        "tools.toml",
        "connections.toml",
    ];
    for (i, name) in names.iter().enumerate() {
        fs::create_dir_all(to.path(name).parent().unwrap()).unwrap();
        let target = elsewhere.path().join(format!("{i}"));
        // One of them leads nowhere.
        if i != 4 {
            fs::write(&target, "").unwrap();
        }
        symlink(target, to.path(name)).unwrap();
    }
    let merged = to.import_all(&archive);
    assert_eq!(merged.files.len(), 0);
    let left: BTreeSet<&str> = merged
        .report
        .left_out
        .iter()
        .map(|(a, _)| a.as_str())
        .collect();
    assert_eq!(left, names.into_iter().collect());
    for name in names {
        assert!(fs::symlink_metadata(to.path(name)).unwrap().is_symlink());
    }
    // What is behind a link can be exported.
    fs::write(elsewhere.path().join("2"), "indent_size = 3").unwrap();
    assert_eq!(to.all().count(Section::CodeStyle), 1);
}

#[test]
fn a_change_meanwhile_stops_it() {
    let archive = filled().all();
    let names = [
        "settings.toml",
        "keymap.toml",
        "code-style.toml",
        "inspections.toml",
        "templates/b.toml",
        "extractors/b.jinja",
        "themes/b.json",
        "tools.toml",
        "connections.toml",
    ];
    for name in names {
        let to = Computer::new();
        let seen = to.setup();
        let merged = merged(&archive, &seen, &judge, &to.every_tick(&archive)).unwrap();
        to.put(name, "# new\n");
        let before = to.files();
        match to.store.import(&merged, &seen) {
            Err(ImportError::Changed(now)) => assert!(!now.is_as(&seen)),
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(to.files(), before, "{name}");
        assert!(!to.path("before-import").exists());
    }
}

#[test]
fn a_failed_write_puts_everything_back() {
    let archive = filled().all();
    let to = Computer::new();
    to.put("code-style.toml", STYLE);
    let seen = to.setup();
    let merged = merged(&archive, &seen, &judge, &to.every_tick(&archive)).unwrap();
    // Where the text of a later file is prepared, a folder is in the way.
    let last = merged.files.keys().last().unwrap();
    assert_eq!(last, "tools.toml");
    fs::create_dir_all(to.path("tools.toml.tmp")).unwrap();
    let before = to.files();
    match to.store.import(&merged, &seen) {
        Err(ImportError::Write { path, put_back, .. }) => {
            assert_eq!((path, put_back), (to.path("tools.toml"), true));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(to.files(), before);
}

#[test]
fn what_is_replaced_is_copied_first() {
    let to = Computer::new();
    to.put("code-style.toml", STYLE);
    to.put("themes/Mein Thema.json", "{}");
    let archive = filled().all();
    let setup = to.setup();
    let merged = merged(&archive, &setup, &judge, &to.every_tick(&archive)).unwrap();
    let copies = to.store.import(&merged, &setup).unwrap().unwrap();
    // The style is the same, so there is no copy of it.
    assert!(!copies.join("code-style.toml").exists());
    let theme = copies.join("themes/Mein Thema.json");
    assert_eq!(fs::read_to_string(theme).unwrap(), "{}");
}

#[test]
fn five_copies_are_kept() {
    let to = Computer::new();
    let theme = ConfigFile::parse("themes/a.json").unwrap();
    to.put("themes/a.json", "0");
    for other in [
        "before-import/mine/a",
        "before-import/2020-01-01 00.00.00 old/a",
        "before-import/2020-01-01 00.00.00/a",
        "before-import/2020-01-02",
    ] {
        to.put(other, "");
    }
    for i in 1..=7 {
        let mut archive = Archive::default();
        archive.files.insert(theme.clone(), i.to_string());
        to.import_all(&archive);
    }
    let mut names: Vec<String> = fs::read_dir(to.path("before-import"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 5 + 3, "{names:?}");
    assert!(names.contains(&"mine".to_string()) && names.contains(&"2020-01-02".to_string()));
    assert!(!names.contains(&"2020-01-01 00.00.00".to_string()));
    // The newest are left.
    let mut kept: Vec<String> = fs::read_dir(to.path("before-import"))
        .unwrap()
        .filter_map(|e| fs::read_to_string(e.unwrap().path().join("themes/a.json")).ok())
        .collect();
    kept.sort();
    assert_eq!(kept, ["2", "3", "4", "5", "6"]);
}

#[test]
fn a_newer_file_here_is_left_alone() {
    let archive = filled().all();
    let to = Computer::new();
    for name in [
        "settings.toml",
        "keymap.toml",
        "tools.toml",
        "connections.toml",
    ] {
        to.put(name, "version = 99\nneeds = \"0.99.0\"\n");
    }
    assert_eq!(to.setup().problems().len(), 4);
    assert_eq!(to.all().count(Section::Keymap), 0);
    let merged = to.import_all(&archive);
    let named =
        merged.report.left_out.iter().filter(|(_, why)| {
            why == "a newer SaveSlot saved it; it needs SaveSlot 0.99.0 or newer"
        });
    assert_eq!(named.count(), 4);
    assert!(to.text("settings.toml").starts_with("version = 99"));
    assert!(
        to.path("themes/Mein Thema.json").exists(),
        "the rest comes in"
    );
}

#[test]
fn reading_the_setup_moves_no_damaged_file() {
    let to = Computer::new();
    let names = [
        "settings.toml",
        "keymap.toml",
        "code-style.toml",
        "inspections.toml",
        "tools.toml",
        "connections.toml",
    ];
    for name in names {
        to.put(name, "= nope");
    }
    let before = to.files();
    let setup = to.setup();
    assert_eq!(setup.problems().len(), names.len());
    assert_eq!(to.files(), before);
    let merged = to.import_all(&filled().all());
    for name in names {
        assert_eq!(to.text(name), "= nope");
        assert!(merged.report.left_out.iter().any(|(a, _)| a == name));
    }
}

#[test]
fn an_export_with_a_secret_writes_no_file() {
    let c = filled();
    c.put("extractors/x.jinja", "-- postgres://u:hunter2@host/db");
    let file = c.path("out.toml");
    fs::write(&file, "there").unwrap();
    let e = c.store.export_archive(&file, &c.all()).unwrap_err();
    let expected = "extractors/x.jinja, line 1 looks like it holds a URL with a password";
    assert_eq!(e.to_string(), expected);
    assert_eq!(fs::read_to_string(&file).unwrap(), "there");
    assert!(!c.path("out.toml.tmp").exists());
}

#[test]
fn every_setting_can_be_exported() {
    let all = settings_of_every_kind();
    let archive = Archive {
        settings: crate::settings::flat_with_colors(&all),
        ..Archive::default()
    };
    assert_eq!(archive.check(), Ok(()));
}

fn settings_of_every_kind() -> UserSettings {
    let mut s = UserSettings::default();
    for part in crate::SqlPart::ALL {
        s.editor.colors.dark.insert(part, crate::Rgb([0; 3]));
        s.editor.colors.light.insert(part, crate::Rgb([0; 3]));
    }
    s.guard.insert("prod-ddl".into(), "allow".into());
    s
}

#[test]
fn an_archive_that_is_too_large_is_refused() {
    let c = Computer::new();
    let mut archive = Archive::default();
    let file = ConfigFile::parse("templates/a.toml").unwrap();
    archive.files.insert(file, "x\n".repeat(9 * 1024 * 1024));
    let path = c.path("out.toml");
    let written = c.store.export_archive(&path, &archive);
    assert!(matches!(written, Err(ExportError::TooLarge)));
    assert!(!path.exists());
    fs::write(&path, archive.to_text()).unwrap();
    let read = c.store.read_archive(&path);
    assert!(matches!(read, Err(ReadArchiveError::TooLarge)));
}

#[test]
fn what_is_no_archive_is_said() {
    let c = Computer::new();
    c.put("binary", "");
    fs::write(c.path("binary"), [0xff, 0xfe, 0x00]).unwrap();
    for name in ["binary", "."] {
        let e = c.store.read_archive(&c.path(name)).unwrap_err();
        assert_eq!(
            e.to_string(),
            "this file is not a settings export of SaveSlot"
        );
    }
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_what_is_written() {
    use std::os::unix::fs::PermissionsExt as _;
    let from = filled();
    let file = from.path("out.toml");
    from.store.export_archive(&file, &from.all()).unwrap();
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(file), 0o600);
    let to = Computer::new();
    to.put("themes/Mein Thema.json", "{}");
    to.import_all(&from.all());
    assert_eq!(mode(to.path("connections.toml")), 0o600);
    assert_eq!(mode(to.path("templates")), 0o700);
    assert_eq!(mode(to.path("before-import")), 0o700);
}

/// A few files of a computer, each there or not, with much in common between two of them.
fn any_computer() -> impl Strategy<Value = Vec<(String, String)>> {
    let one = |name: &'static str, texts: &'static [&'static str]| {
        prop::option::weighted(0.7, prop::sample::select(texts))
            .prop_map(move |text| text.map(|t| (name.to_string(), t.to_string())))
    };
    (
        one(
            "settings.toml",
            &[
                "version = 2\n[data]\npage_size = 100\n[guard]\nprod-ddl = \"allow\"\n",
                "version = 2\n[data]\npage_size = 200\n[editor.colors.dark]\nstring = \"#010203\"\n",
                "version = 2\n[map]\ntile_url = \"https://a/{z}\"\ntile_attribution = \"A\"\n",
                "version = 2\n[map]\ntile_url = \"https://b/{z}\"\ntiles = true\n[guard]\nprod-ddl = \"block\"\n",
            ],
        ),
        one(
            "keymap.toml",
            &[
                "preset = \"vscode\"\n[sql-editor]\nRun = [\"f5\"]\n",
                "[sql-editor]\nRun = [\"f6\"]\n[linux.main-window]\nFind = []\n",
            ],
        ),
        one(
            "code-style.toml",
            &[STYLE, "indent_size = 4\n", "wrap = { select = false, join = true }\n"],
        ),
        one("themes/a.json", &["{}", "[]"]),
        one("themes/A b.json", &["{}", "[1]"]),
        one(
            "tools.toml",
            &[
                "[[tool]]\nname = \"Lint\"\nprogram = \"/a\"\n",
                "[[tool]]\nname = \"lint\"\nprogram = \"/b\"\n[[tool]]\nname = \"X\"\nprogram = \"/x\"\n",
            ],
        ),
    )
        .prop_map(|(a, b, c, d, e, f)| [a, b, c, d, e, f].into_iter().flatten().collect())
}

/// Everything a computer has, by name and without its value.
fn names_of(archive: &Archive, setup: &Setup) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = archive.settings.keys().cloned().collect();
    names.extend(archive.files.keys().map(|f| f.path().to_lowercase()));
    names.extend(archive.tools.iter().map(|t| t.name.to_lowercase()));
    let entries = setup.keymap.entries.iter();
    names.extend(entries.map(|e| format!("{} {:?}", e.command, e.area)));
    names
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]

    #[test]
    fn importing_twice_changes_nothing_and_nothing_is_ever_removed(
        from in any_computer(), to in any_computer(), ticked in any::<u64>(),
    ) {
        let (source, target) = (Computer::new(), Computer::new());
        from.iter().for_each(|(name, text)| source.put(name, text));
        to.iter().for_each(|(name, text)| target.put(name, text));
        let archive = source.all();
        let before = names_of(&target.all(), &target.setup());

        let mut ticks = target.every_tick(&archive);
        let mut bit = ticked;
        let mut keep = || { bit = bit.rotate_left(1); bit & 1 == 1 };
        ticks.sections.retain(|_| keep());
        ticks.careful.retain(|_| keep());
        target.import(&archive, &ticks);
        let after = names_of(&target.all(), &target.setup());
        // A map from elsewhere takes the place of the old one as a whole.
        let gone: Vec<_> = before.difference(&after).filter(|n| !n.starts_with("map.")).collect();
        prop_assert!(gone.is_empty(), "{:?}", gone);

        target.import_all(&archive);
        let files = target.files();
        let again = target.import_all(&archive);
        prop_assert!(again.files.is_empty(), "{:?}", again.files);
        prop_assert_eq!(target.files(), files);
        let preview = target.preview(&archive);
        prop_assert!(preview.careful.is_empty(), "{:?}", preview.careful);
        prop_assert!(preview.sections.iter().all(|s| s.items.is_empty()), "{:?}", preview.sections);
    }
}
