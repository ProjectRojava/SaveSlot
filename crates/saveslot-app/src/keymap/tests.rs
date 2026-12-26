use saveslot_core::keymap::Command;

use super::*;

#[test]
fn the_presets_are_whole_on_every_system() {
    for os in Os::ALL {
        let base = read_preset(Preset::SaveSlot, os);
        assert_eq!(base.skipped, [], "{os:?}");
        let table = Table::build(&CATALOGUE, &base.entries, &[], &[]);
        assert_eq!(table.conflicts(), [], "{os:?}");
        // A pair that shares a key has to be reviewed and added to `MEANT` on purpose.
        let mut hidden: Vec<(&str, &str)> = table
            .rows()
            .iter()
            .flat_map(|r| {
                table
                    .hidden_by(r.command.name, r.area)
                    .into_iter()
                    .map(|(_, inner)| (r.command.name, inner.command.name))
            })
            .collect();
        hidden.sort_unstable();
        hidden.dedup();
        assert_eq!(hidden, [], "{os:?}");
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
    let all = action_entries(&table, &BTreeMap::new());
    let find = all.iter().find(|e| e.action == "FindAction").unwrap();
    assert_eq!(find.title, "Find action");
    assert!(find.keys.iter().any(|k| k.contains("Shift+A")));
    let copy = all.iter().find(|e| e.action == "CopyDdl").unwrap();
    assert!(copy.keys.is_empty());
    assert_eq!(copy.where_, "tree context menu");
    assert!(!all.iter().any(|e| e.action == "Undo"));
    let with = action_entries(
        &table,
        &[("ctrl-alt-f".to_owned(), "FindAction".to_owned())].into(),
    );
    let f = with.iter().find(|e| e.action == "FindAction").unwrap();
    assert!(f.keys.iter().any(|k| k == "Ctrl+Alt+F"));
    assert_eq!(humanize("OpenData"), "Open data");
}
