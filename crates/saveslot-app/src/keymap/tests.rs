use saveslot_core::keymap::Command;

use super::*;

fn table_on(preset: Preset, os: Os) -> Table {
    let base = read_preset(Preset::SaveSlot, os);
    let chosen = read_preset(preset, os);
    let chosen: &[Entry] = match preset {
        Preset::SaveSlot => &[],
        _ => &chosen.entries,
    };
    Table::build(&CATALOGUE, &base.entries, chosen, &[])
}

#[test]
fn every_preset_is_whole_on_every_system() {
    for (preset, os) in Preset::ALL
        .into_iter()
        .flat_map(|p| Os::ALL.map(|os| (p, os)))
    {
        assert_eq!(read_preset(preset, os).skipped, [], "{preset:?} {os:?}");
        let table = table_on(preset, os);
        assert_eq!(table.conflicts(), [], "{preset:?} {os:?}");
        // A pair that shares a key has to be reviewed and added to `MEANT` on purpose.
        let mut hidden: Vec<(String, &str, &str)> = table
            .rows()
            .iter()
            .flat_map(|r| {
                table
                    .hidden_by(r.command.name, r.area)
                    .into_iter()
                    .map(|(k, inner)| (k.to_string(), r.command.name, inner.command.name))
            })
            .collect();
        hidden.sort_unstable();
        hidden.dedup();
        assert_eq!(hidden, [], "{preset:?} {os:?}");
        // What a preset takes from another command has to be written down in it.
        let lost: Vec<_> = table
            .rows()
            .iter()
            .filter(|r| !r.lost.is_empty())
            .map(|r| (r.command.name, &r.lost))
            .collect();
        assert_eq!(lost, [], "{preset:?} {os:?}");
    }
}

#[test]
fn the_presets_say_no_more_than_the_difference() {
    for preset in [Preset::DataGrip, Preset::VsCode] {
        for os in Os::ALL {
            let base = read_preset(Preset::SaveSlot, os).entries;
            let same: Vec<Entry> = read_preset(preset, os)
                .entries
                .into_iter()
                .filter(|e| base.contains(e))
                .collect();
            assert_eq!(same, [], "{preset:?} {os:?}");
        }
    }
}

#[test]
fn datagrip_has_every_shortcut_with_an_equivalent() {
    for (command, area, keys, mac) in DATAGRIP_EQUIVALENTS {
        for os in Os::ALL {
            let wanted = if os == Os::MacOs { mac } else { keys };
            let wanted: Vec<Keys> = wanted
                .split(", ")
                .filter(|k| !k.is_empty())
                .map(|k| Keys::parse(k, os).unwrap())
                .collect();
            let table = table_on(Preset::DataGrip, os);
            let row = table.row(command, *area).unwrap();
            assert_eq!(row.keys, wanted, "{command} in {area:?} on {os:?}");
        }
    }
}

#[test]
fn the_catalogue_names_everything_once_and_says_what_it_does() {
    let mut names: Vec<&str> = CATALOGUE.commands.iter().map(|c| c.name).collect();
    names.sort_unstable();
    let all = names.len();
    names.dedup();
    assert_eq!(names.len(), all, "a command is there twice");
    for Command { name, places, .. } in CATALOGUE.commands {
        assert!(!places.is_empty(), "{name} works nowhere");
        for (area, help) in *places {
            assert!(!help.is_empty(), "{name} in {area:?} says nothing");
        }
    }
    for (old, new) in CATALOGUE.aliases {
        assert!(!names.contains(old), "{old} is an alias and a command");
        assert!(names.contains(new), "{old} stands for {new}, which is gone");
    }
    for (outer, inner) in CATALOGUE.meant {
        assert!(
            names.contains(outer) && names.contains(inner),
            "{outer}, {inner}"
        );
    }
    for (name, _) in TEXT_COMMANDS {
        assert!(names.contains(name), "{name}");
    }
}

/// `kept_names.txt` has every action of a release with its area, as people write them in
/// `keymap.toml` (ADR-107). A release adds its new ones; no line is taken out. An action that gets
/// another name needs an alias.
#[test]
fn an_action_of_a_release_keeps_its_name_and_area() {
    let gone: Vec<&str> = include_str!("kept_names.txt")
        .lines()
        .filter(|line| {
            let (area, name) = line.split_once(' ').unwrap();
            let alias = CATALOGUE.aliases.iter().find(|(old, _)| *old == name);
            let name = alias.map_or(name, |(_, new)| *new);
            let command = CATALOGUE.commands.iter().find(|c| c.name == name);
            !command.is_some_and(|c| c.places.iter().any(|(a, _)| a.name() == area))
        })
        .collect();
    assert_eq!(gone, [""; 0]);
}

#[test]
fn a_command_that_cannot_have_a_shortcut_or_had_none_says_how_it_is_reached() {
    let table = table_of(&KeymapFile::default());
    for c in CATALOGUE.commands {
        let bound = table
            .rows()
            .iter()
            .any(|r| r.command == c && !r.keys.is_empty());
        let text = matches!(c.places, [(Area::Text, _)]);
        assert!(bound || text || !c.reached.is_empty(), "{}", c.name);
    }
}

#[test]
fn find_action_lists_every_action_once_with_its_keys() {
    let table = table_of(&KeymapFile::default());
    let all = action_entries(&table);
    let find = all.iter().find(|e| e.action == "FindAction").unwrap();
    assert_eq!(find.title, "Find action");
    assert!(find.keys.iter().any(|k| k.contains("Shift+A")));
    let copy = all.iter().find(|e| e.action == "CopyDdl").unwrap();
    assert!(copy.keys.is_empty());
    assert_eq!(copy.where_, "tree context menu");
    assert!(!all.iter().any(|e| e.action == "Undo"));
    assert_eq!(humanize("OpenData"), "Open data");
}

/// The shortcuts of a command in one keymap (its tables for `Os::ALL`), in one cell.
fn cell(tables: &[Table; 3], command: &str, area: Area) -> String {
    let [mac, windows, linux] = tables.each_ref().map(|table| {
        let row = table.row(command, area).unwrap();
        let keys: Vec<String> = row.keys.iter().map(ToString::to_string).collect();
        keys.join(" or ").replace('|', "\\|")
    });
    let say = |keys: &str| {
        if keys.is_empty() {
            "none".to_owned()
        } else {
            keys.to_owned()
        }
    };
    let mut out = if mac == windows {
        windows.clone()
    } else if mac == windows.replace("Ctrl+", "Cmd+") {
        windows.replace("Ctrl+", "Ctrl/Cmd+")
    } else {
        format!("{}, macOS {}", say(&windows), say(&mac))
    };
    if linux != windows {
        out.push_str(&format!(", Linux {}", say(&linux)));
    }
    out
}

/// The tables of `docs/user/customization.md`.
fn documented() -> String {
    let all = Preset::ALL.map(|preset| Os::ALL.map(|os| table_on(preset, os)));
    let mut out = String::new();
    for area in Area::ALL {
        let mut rows = String::new();
        for row in all[0][0].rows().iter().filter(|r| r.area == area) {
            let [ours, theirs @ ..] = all.each_ref().map(|t| cell(t, row.command.name, area));
            if ours.is_empty() && theirs.iter().all(String::is_empty) {
                continue;
            }
            let places = row.command.places;
            let what = places.iter().find(|(a, _)| *a == area).unwrap().1;
            let [datagrip, vscode] = theirs.map(|t| match t {
                t if t == ours => "same".to_owned(),
                t if t.is_empty() => "none".to_owned(),
                t => t,
            });
            let ours = if ours.is_empty() { "none" } else { &ours };
            rows.push_str(&format!("| {what} | {ours} | {datagrip} | {vscode} |\n"));
        }
        if !rows.is_empty() {
            out.push_str(&format!(
                "\n### {}\n\n| | SaveSlot | DataGrip | VS Code |\n|---|---|---|---|\n{rows}",
                area_title(area)
            ));
        }
    }
    out
}

#[test]
fn the_user_docs_name_the_shortcuts_in_use() {
    let docs = include_str!("../../../../docs/user/customization.md").replace("\r\n", "\n");
    let (_, rest) = docs.split_once("<!-- shortcuts -->\n").unwrap();
    let (written, _) = rest.split_once("\n<!-- end of shortcuts -->").unwrap();
    let right = documented();
    assert!(
        written == right,
        "docs/user/customization.md should hold these tables:\n<<<{right}>>>"
    );
}

#[test]
fn run_configurations_tools_and_the_settings_archive_have_no_keys_in_any_preset() {
    for (preset, os) in Preset::ALL
        .into_iter()
        .flat_map(|p| Os::ALL.map(|os| (p, os)))
    {
        let all = action_entries(&table_on(preset, os));
        for command in [
            "RunLastConfiguration",
            "ChooseRunConfiguration",
            "SaveAsRunConfiguration",
            "EditRunConfigurations",
            "RunExternalTool",
            "EditExternalTools",
            "ExportSettings",
            "ImportSettings",
        ] {
            let entry = all.iter().find(|a| a.action == command).unwrap();
            assert_eq!(entry.keys, Vec::<String>::new(), "{preset:?} {os:?}");
        }
    }
}
