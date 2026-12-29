use proptest::prelude::*;

use super::*;
use crate::keymap::test_catalogue::{CATALOGUE, COMMANDS, entry, keys};

fn build(base: &[Entry], preset: &[Entry], user: &[Entry]) -> Table {
    Table::build(&CATALOGUE, base, preset, user)
}

fn shown(table: &Table, command: &str, area: Area) -> Vec<String> {
    let row = table.row(command, area).unwrap();
    row.keys.iter().map(Keys::gpui).collect()
}

#[test]
fn the_users_entry_beats_the_preset_and_the_preset_the_default() {
    let base = [
        entry(Area::SqlEditor, "Run", &["f1"]),
        entry(Area::SqlEditor, "RunAll", &["f2"]),
        entry(Area::MainWindow, "Back", &["f3", "f4"]),
    ];
    let preset = [
        entry(Area::SqlEditor, "RunAll", &["f5"]),
        entry(Area::MainWindow, "Back", &["f6"]),
    ];
    let user = [entry(Area::MainWindow, "Back", &["f7"])];
    let t = build(&base, &preset, &user);
    for (command, area, want, source) in [
        ("Run", Area::SqlEditor, "f1", Source::SaveSlot),
        ("RunAll", Area::SqlEditor, "f5", Source::Preset),
        ("Back", Area::MainWindow, "f7", Source::User),
    ] {
        assert_eq!(shown(&t, command, area), [want]);
        assert_eq!(t.row(command, area).unwrap().source, source, "{command}");
    }
    assert!(shown(&t, "Quit", Area::Everywhere).is_empty());
    assert!(t.row("Quit", Area::Text).is_none());
    // It cannot have a shortcut, so it is not in the table.
    assert!(t.row("DropThis", Area::Explorer).is_none());
}

#[test]
fn a_key_the_preset_takes_leaves_the_other_command_without_it_and_says_who_has_it() {
    let base = [entry(Area::SqlEditor, "Run", &["f1", "f2"])];
    let preset = [entry(Area::SqlEditor, "RunAll", &["f1"])];
    let t = build(&base, &preset, &[]);
    assert_eq!(shown(&t, "Run", Area::SqlEditor), ["f2"]);
    assert_eq!(
        t.row("Run", Area::SqlEditor).unwrap().lost,
        [(keys("f1"), "RunAll")]
    );
    // That is how presets are meant to work.
    assert_eq!(t.conflicts(), []);
}

#[test]
fn an_empty_entry_removes_the_shortcut() {
    let base = [entry(Area::SqlEditor, "Run", &["f1"])];
    let t = build(&base, &[], &[entry(Area::SqlEditor, "Run", &[])]);
    assert!(shown(&t, "Run", Area::SqlEditor).is_empty());
    assert_eq!(t.runs(&keys("f1")).len(), 0);
}

#[test]
fn of_two_user_entries_on_one_key_the_first_wins_and_both_are_a_conflict() {
    let user = [
        entry(Area::SqlEditor, "RunAll", &["f1"]),
        entry(Area::SqlEditor, "Run", &["f1"]),
    ];
    let t = build(&[], &[], &user);
    assert_eq!(shown(&t, "RunAll", Area::SqlEditor), ["f1"]);
    assert!(shown(&t, "Run", Area::SqlEditor).is_empty());
    assert_eq!(
        t.conflicts(),
        [Conflict::Same {
            keys: keys("f1"),
            area: Area::SqlEditor,
            winner: "RunAll",
            loser: "Run",
        }]
    );
}

#[test]
fn an_inner_area_hides_an_outer_one_but_not_the_other_way_round() {
    let base = [
        entry(Area::MainWindow, "Back", &["f1"]),
        entry(Area::SqlEditor, "Run", &["f1"]),
        entry(Area::Explorer, "Open", &["f1"]),
        entry(Area::MainWindow, "Find", &["ctrl-f"]),
        entry(Area::Text, "FindInText", &["ctrl-f"]),
    ];
    let t = build(&base, &[], &[]);
    let hidden = |c, a| -> Vec<&str> {
        t.hidden_by(c, a)
            .iter()
            .map(|(_, r)| r.command.name)
            .collect()
    };
    assert_eq!(hidden("Back", Area::MainWindow), ["Open", "Run"]);
    assert!(hidden("Run", Area::SqlEditor).is_empty());
    assert!(hidden("Open", Area::Explorer).is_empty());
    // A reviewed pair.
    assert!(hidden("Find", Area::MainWindow).is_empty());
    assert_eq!(t.conflicts(), []);
    let runs: Vec<&str> = t.runs(&keys("f1")).iter().map(|r| r.command.name).collect();
    assert_eq!(runs, ["Open", "Run", "Back"]);
}

#[test]
fn a_command_knows_whose_keys_it_takes_further_out() {
    let t = build(
        &[
            entry(Area::MainWindow, "Find", &["ctrl-f"]),
            entry(Area::MainWindow, "Back", &["f5"]),
            entry(Area::SqlEditor, "Run", &["f5"]),
            entry(Area::Text, "FindInText", &["ctrl-f", "f5"]),
        ],
        &[],
        &[],
    );
    let names = |command, area| -> Vec<&str> {
        let found = t.hides(command, area);
        found.iter().map(|(_, r)| r.command.name).collect()
    };
    // Find and its twin in a text field are meant so.
    assert_eq!(names("FindInText", Area::Text), ["Back", "Run"]);
    assert_eq!(names("Run", Area::SqlEditor), ["Back"]);
    assert!(names("Back", Area::MainWindow).is_empty());
}

#[test]
fn a_command_does_not_hide_itself() {
    let base = [
        entry(Area::SqlEditor, "Docs", &["f1"]),
        entry(Area::Explorer, "Docs", &["f1"]),
    ];
    let t = build(&base, &[], &[]);
    assert!(t.hidden_by("Docs", Area::Explorer).is_empty());
    assert_eq!(t.runs(&keys("f1")).len(), 2);
}

#[test]
fn a_key_that_starts_a_longer_one_is_a_conflict_where_both_can_apply() {
    let long = entry(Area::MainWindow, "Back", &["ctrl-k ctrl-s"]);
    let waits = Conflict::Waits {
        short: keys("ctrl-k"),
        long: keys("ctrl-k ctrl-s"),
    };
    for short in [
        entry(Area::MainWindow, "Find", &["ctrl-k"]),
        entry(Area::SqlEditor, "Run", &["ctrl-k"]),
        entry(Area::Everywhere, "Quit", &["ctrl-k"]),
    ] {
        let t = build(&[long.clone(), short], &[], &[]);
        assert_eq!(t.conflicts(), std::slice::from_ref(&waits));
    }
    // The tree and the editor never have the focus together.
    let t = build(
        &[
            entry(Area::Explorer, "Open", &["ctrl-k"]),
            entry(Area::SqlEditor, "Run", &["ctrl-k ctrl-s"]),
        ],
        &[],
        &[],
    );
    assert_eq!(t.conflicts(), []);
}

#[test]
fn taking_a_key_leaves_one_owner() {
    let base = [
        entry(Area::SqlEditor, "Run", &["f1", "f2"]),
        entry(Area::SqlEditor, "RunAll", &["f3"]),
        entry(Area::Text, "Undo", &["ctrl-z"]),
    ];
    // From a command as shipped, from one the user changed, and from an inner area.
    for (mut user, from, key, left) in [
        (vec![], ("Run", Area::SqlEditor), "f1", vec!["f2"]),
        (
            vec![entry(Area::SqlEditor, "Run", &["f5"])],
            ("Run", Area::SqlEditor),
            "f5",
            vec![],
        ),
        (vec![], ("Undo", Area::Text), "ctrl-z", vec![]),
    ] {
        let t = build(&base, &[], &user);
        take(&mut user, &t, &keys(key), from, ("RunAll", Area::SqlEditor));
        let t = build(&base, &[], &user);
        assert_eq!(shown(&t, "RunAll", Area::SqlEditor), ["f3", key]);
        assert_eq!(shown(&t, from.0, from.1), left);
        assert_eq!(t.runs(&keys(key)).len(), 1);
        assert_eq!(t.conflicts(), []);
    }
}

#[test]
fn a_command_that_lost_its_key_gets_it_back_when_the_other_is_reset() {
    let base = [
        entry(Area::SqlEditor, "Run", &["f1"]),
        entry(Area::SqlEditor, "RunAll", &["f3"]),
    ];
    let mut user = vec![];
    let t = build(&base, &[], &user);
    take(
        &mut user,
        &t,
        &keys("f1"),
        ("Run", Area::SqlEditor),
        ("RunAll", Area::SqlEditor),
    );
    let t = build(&base, &[], &user);
    set(&mut user, &t, "RunAll", Area::SqlEditor, vec![keys("f3")]);
    assert_eq!(user, []);
    assert_eq!(
        shown(&build(&base, &[], &user), "Run", Area::SqlEditor),
        ["f1"]
    );
}

#[test]
fn setting_what_the_preset_has_leaves_no_entry() {
    let base = [
        entry(Area::SqlEditor, "Run", &["f1"]),
        entry(Area::SqlEditor, "History", &["f4"]),
    ];
    let preset = [entry(Area::SqlEditor, "RunAll", &["f4"])];
    let mut user = vec![];
    let t = build(&base, &preset, &user);
    set(&mut user, &t, "Run", Area::SqlEditor, vec![keys("f2")]);
    assert_eq!(user, [entry(Area::SqlEditor, "Run", &["f2"])]);
    set(&mut user, &t, "Run", Area::SqlEditor, vec![keys("f3")]);
    assert_eq!(user, [entry(Area::SqlEditor, "Run", &["f3"])]);
    set(&mut user, &t, "Run", Area::SqlEditor, vec![keys("f1")]);
    assert_eq!(user, []);
    // The preset gives F4 away, so having it is a change, and having none is not.
    set(&mut user, &t, "History", Area::SqlEditor, vec![]);
    assert_eq!(user, []);
    set(&mut user, &t, "History", Area::SqlEditor, vec![keys("f4")]);
    assert_eq!(user.len(), 1);
    // What the table does not know is left alone.
    set(&mut user, &t, "Run", Area::Text, vec![keys("f1")]);
    assert_eq!(user.len(), 1);
}

fn any_entries() -> impl Strategy<Value = Vec<Entry>> {
    let keys = prop::collection::vec("(ctrl-)?(f[1-5]|k)( f1)?", 0..3);
    prop::collection::vec((0..COMMANDS.len(), 0..2_usize, keys), 0..10).prop_map(|all| {
        all.into_iter()
            .map(|(i, place, keys)| {
                let places = COMMANDS[i].places;
                let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                entry(places[place % places.len()].0, COMMANDS[i].name, &keys)
            })
            .collect()
    })
}

/// As in a file: one entry per command and area.
fn one_each(mut entries: Vec<Entry>) -> Vec<Entry> {
    let mut seen = Vec::new();
    entries.retain(|e| {
        let new = !seen.contains(&(e.command, e.area));
        seen.push((e.command, e.area));
        new
    });
    entries
}

#[test]
fn old_overrides_become_entries_of_the_commands_own_areas() {
    let base = [
        entry(Area::SqlEditor, "Run", &["ctrl-enter"]),
        entry(Area::Explorer, "Docs", &["f1"]),
    ];
    let table = build(&base, &[], &[]);
    let old = [
        ("ctrl-alt-q", "Run"),
        ("ctrl-alt-h", "ToggleHistory"),
        ("ctrl-alt-w", "NoSuch"),
        ("f3", "DropThis"),
        ("not a key", "Quit"),
        ("space", "Docs"),
        ("x", "Run"),
    ];
    let old = old.map(|(k, a)| (k.to_owned(), a.to_owned())).into();
    let (entries, skipped) = from_overrides(&old, &table, Os::Linux);
    assert_eq!(
        entries,
        [
            entry(Area::SqlEditor, "History", &["ctrl-alt-h"]),
            entry(Area::SqlEditor, "Run", &["ctrl-enter", "ctrl-alt-q"]),
            // Space would never reach a command of the editor.
            entry(Area::Explorer, "Docs", &["f1", "space"]),
        ]
    );
    let skipped: Vec<&str> = skipped.iter().map(|s| s.place.as_str()).collect();
    assert_eq!(
        skipped,
        [
            "ctrl-alt-w = \"NoSuch\"",
            "f3 = \"DropThis\"",
            "not a key = \"Quit\"",
            "x = \"Run\"",
        ]
    );
}

#[test]
fn moving_old_overrides_twice_changes_nothing() {
    let old = [("ctrl-alt-q".to_owned(), "Run".to_owned())].into();
    let base = [entry(Area::SqlEditor, "Run", &["ctrl-enter"])];
    let (once, _) = from_overrides(&old, &build(&base, &[], &[]), Os::Linux);
    let (twice, _) = from_overrides(&old, &build(&base, &[], &once), Os::Linux);
    assert_eq!(once, twice);
}

proptest! {
    #[test]
    fn no_two_rows_of_an_area_share_a_key(
        base in any_entries(), preset in any_entries(), user in any_entries()
    ) {
        let t = build(&base, &preset, &user);
        let mut seen = std::collections::HashSet::new();
        for row in t.rows() {
            for k in &row.keys {
                prop_assert!(seen.insert((row.area, k.clone())), "{k} twice in {:?}", row.area);
            }
        }
    }

    #[test]
    fn the_order_inside_a_preset_does_not_matter(
        (base, base2) in any_entries().prop_map(one_each)
            .prop_flat_map(|e| (Just(e.clone()), Just(e).prop_shuffle())),
        (preset, preset2) in any_entries().prop_map(one_each)
            .prop_flat_map(|e| (Just(e.clone()), Just(e).prop_shuffle())),
        user in any_entries(),
    ) {
        let (a, b) = (build(&base, &preset, &user), build(&base2, &preset2, &user));
        prop_assert_eq!(a.rows(), b.rows());
        prop_assert_eq!(a.conflicts(), b.conflicts());
    }
}
