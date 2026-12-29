use proptest::prelude::*;

use super::*;
use crate::keymap::{Area, Os};

fn p(text: &str, os: Os) -> Keys {
    Keys::parse(text, os).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[test]
fn keys_are_one_spelling_whatever_way_they_are_written() {
    assert_eq!(p("secondary-e", Os::MacOs), p("cmd-e", Os::MacOs));
    assert_eq!(p("secondary-e", Os::Linux), p("ctrl-e", Os::Linux));
    // Explain on Windows and Linux before there was a keymap file.
    assert_eq!(p("ctrl-ctrl-alt-e", Os::Linux), p("alt-ctrl-e", Os::Linux));
    assert_eq!(p("ctrl-E", Os::Linux), p("ctrl-shift-e", Os::Linux));
    assert_eq!(p("super-e", Os::Linux), p("cmd-e", Os::Linux));
    assert_eq!(p("ctrl-k   ctrl-s", Os::Linux).gpui(), "ctrl-k ctrl-s");
    assert_eq!(p("cmd-shift-alt-e", Os::MacOs).gpui(), "alt-shift-cmd-e");
}

/// Every system reports the sign that Shift makes, without Shift.
#[test]
fn a_sign_with_shift_is_the_sign_it_types() {
    for os in Os::ALL {
        for (text, typed) in [
            ("ctrl-shift--", "ctrl-_"),
            ("ctrl-shift-/", "ctrl-?"),
            ("alt-shift-[", "alt-{"),
            ("ctrl-shift-1", "ctrl-!"),
            ("ctrl-shift-?", "ctrl-?"),
            ("ctrl-k shift-=", "ctrl-k +"),
        ] {
            assert_eq!(p(text, os), p(typed, os), "{text}");
            assert_eq!(p(text, os).gpui(), typed);
        }
        // Letters and named keys keep it.
        for text in ["ctrl-shift-e", "shift-tab", "shift-f3", "ctrl-shift-space"] {
            assert_eq!(p(text, os).gpui(), text);
        }
    }
}

#[test]
fn files_name_the_main_modifier_so_that_another_system_can_read_them() {
    assert_eq!(p("cmd-e", Os::MacOs).for_file(Os::MacOs), "secondary-e");
    assert_eq!(p("ctrl-e", Os::MacOs).for_file(Os::MacOs), "ctrl-e");
    assert_eq!(
        p("ctrl-e", Os::Windows).for_file(Os::Windows),
        "secondary-e"
    );
    assert_eq!(p("cmd-e", Os::Linux).for_file(Os::Linux), "cmd-e");
}

#[test]
fn keys_that_type_and_keys_that_start_others_are_known() {
    let p = |t| p(t, Os::Linux);
    for t in ["a", "shift-a", "space", "/", "-"] {
        assert!(p(t).types_text(), "{t}");
    }
    for t in ["ctrl-a", "alt-1", "f5", "enter", "delete", "shift shift"] {
        assert!(!p(t).types_text(), "{t}");
    }
    assert!(p("ctrl-k").starts(&p("ctrl-k ctrl-s")));
    assert!(!p("ctrl-k").starts(&p("ctrl-k")));
    assert!(!p("ctrl-k ctrl-s").starts(&p("ctrl-k")));
}

#[test]
fn keys_are_shown_as_people_read_them() {
    for (text, shown) in [
        ("ctrl-shift-e", "Ctrl+Shift+E"),
        ("cmd-shift-a", "Cmd+Shift+A"),
        ("ctrl-pageup", "Ctrl+PageUp"),
        ("escape", "Esc"),
        ("f5", "F5"),
        ("ctrl--", "Ctrl+-"),
        ("ctrl-k ctrl-s", "Ctrl+K Ctrl+S"),
        ("shift shift", "Shift Shift"),
    ] {
        assert_eq!(p(text, Os::Linux).to_string(), shown);
    }
    let steps = p("ctrl-shift-= ctrl-+", Os::Linux).caps();
    assert_eq!(steps, [vec!["Ctrl", "+"], vec!["Ctrl", "+"]]);
}

#[test]
fn keys_that_move_or_edit_are_fixed_in_text() {
    for t in [
        "enter",
        "shift-enter",
        "home",
        "shift-left",
        "tab",
        "delete",
    ] {
        assert!(p(t, Os::Linux).is_fixed_in_text(), "{t}");
        assert!(Area::Text.refusal(&p(t, Os::Linux)).is_some(), "{t}");
        assert!(Area::SqlEditor.refusal(&p(t, Os::Linux)).is_some(), "{t}");
        assert!(Area::DataGrid.refusal(&p(t, Os::Linux)).is_none(), "{t}");
    }
    for t in ["ctrl-enter", "alt-left", "f5", "insert"] {
        assert!(!p(t, Os::Linux).is_fixed_in_text(), "{t}");
        assert!(Area::Text.refusal(&p(t, Os::Linux)).is_none(), "{t}");
    }
    // What a text field hands on, and the area around it uses.
    for (area, t) in [
        (Area::SqlEditor, "escape"),
        (Area::CellEditor, "shift-tab"),
        (Area::FindBar, "shift-enter"),
        (Area::Search, "down"),
    ] {
        assert!(area.refusal(&p(t, Os::Linux)).is_none(), "{t}");
    }
    assert!(Area::SqlEditor.refusal(&p("a", Os::Linux)).is_some());
    assert!(Area::DataGrid.refusal(&p("a", Os::Linux)).is_none());
}

#[test]
fn what_is_not_a_key_is_refused_with_the_reason() {
    for ok in [
        "ctrl-shift-e",
        "f1",
        "escape",
        "ctrl-/",
        "ctrl-,",
        "g d",
        "ctrl--",
        "alt-pageup",
        "f24",
        "shift shift",
        "é",
    ] {
        assert!(Keys::parse(ok, Os::Linux).is_ok(), "{ok}");
    }
    assert_eq!(p("ctrl--", Os::Linux).gpui(), "ctrl--");
    let problem = |t| Keys::parse(t, Os::Linux).unwrap_err();
    assert_eq!(problem(""), KeysProblem::Empty);
    assert_eq!(problem("  "), KeysProblem::Empty);
    assert_eq!(
        problem("hyper-x"),
        KeysProblem::UnknownModifier("hyper".into())
    );
    for (text, key) in [
        ("ctrl-alt-wx", "wx"),
        ("f25", "f25"),
        ("ctrl-", ""),
        ("shift", "shift"),
    ] {
        assert_eq!(problem(text), KeysProblem::UnknownKey(key.into()), "{text}");
    }
    assert_eq!(
        problem("shift ctrl-a"),
        KeysProblem::UnknownKey("shift".into())
    );
    assert_eq!(problem("ctrl-a ctrl-b ctrl-c"), KeysProblem::TooLong);
}

proptest! {
    #[test]
    fn any_text_is_read_or_refused(text in ".{0,24}") {
        for os in Os::ALL {
            if let Ok(k) = Keys::parse(&text, os) {
                prop_assert_eq!(Keys::parse(&k.for_file(os), os), Ok(k.clone()));
                prop_assert_eq!(Keys::parse(&k.gpui(), os), Ok(k));
            }
        }
    }

    #[test]
    fn keys_survive_being_written(
        presses in prop::collection::vec(
            ("(ctrl-)?(alt-)?(shift-)?(cmd-)?", "[a-z0-9/,.=+-]|f[1-9]|enter|space|left"), 1..=2)
    ) {
        let text: Vec<String> = presses.iter().map(|(m, k)| format!("{m}{k}")).collect();
        for os in Os::ALL {
            let k = Keys::parse(&text.join(" "), os).unwrap();
            prop_assert_eq!(Keys::parse(&k.for_file(os), os), Ok(k));
        }
    }
}

#[test]
fn keys_the_system_takes_for_itself_are_known() {
    let taken = |text: &str, os: Os| Keys::parse(text, os).unwrap().is_taken_by_system(os);
    for text in ["cmd-tab", "cmd-space"] {
        assert!(taken(text, Os::MacOs), "{text}");
        assert!(!taken(text, Os::Linux), "{text}");
    }
    for text in ["alt-tab", "alt-f4", "ctrl-alt-delete"] {
        assert!(taken(text, Os::Windows), "{text}");
        assert!(taken(text, Os::Linux), "{text}");
        assert!(!taken(text, Os::MacOs), "{text}");
    }
    assert!(!taken("ctrl-k", Os::Windows));
}
