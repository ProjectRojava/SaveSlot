use proptest::prelude::*;

use super::*;

fn tool(arguments: &[&str]) -> ExternalTool {
    ExternalTool {
        name: "Lint".into(),
        program: "lint".into(),
        arguments: arguments.iter().map(|a| (*a).to_string()).collect(),
        folder: String::new(),
        output: ToolOutput::Tasks,
    }
}

fn value(p: Placeholder) -> Result<String, String> {
    Ok(match p {
        Placeholder::File => "/a b/it's.sql",
        Placeholder::FileDir => "/a b",
        Placeholder::Selection => "select 1",
        Placeholder::Host => "db",
        Placeholder::Port => "5432",
        Placeholder::Db => "shop",
        Placeholder::User => "app",
    }
    .into())
}

fn arguments(given: &[&str]) -> Vec<String> {
    tool(given).expand(value).unwrap().arguments
}

#[test]
fn each_placeholder_becomes_its_value_in_one_argument() {
    assert_eq!(arguments(&["--in=$FILE"]), ["--in=/a b/it's.sql"]);
    assert_eq!(arguments(&["${FILE}_backup"]), ["/a b/it's.sql_backup"]);
    assert_eq!(arguments(&["$$5", "a$$"]), ["$5", "a$"]);
    assert_eq!(arguments(&["$FILE_DIR/x"]), ["/a b/x"]);
    assert_eq!(
        arguments(&[
            "$SELECTION",
            "$DATASOURCE_HOST:$DATASOURCE_PORT/$DATASOURCE_DB",
            "$DATASOURCE_USER"
        ]),
        ["select 1", "db:5432/shop", "app"]
    );
    let mut t = tool(&[]);
    t.folder = "$FILE_DIR/out".into();
    assert_eq!(t.expand(value).unwrap().folder.as_deref(), Some("/a b/out"));
    t.folder.clear();
    assert_eq!(t.expand(value).unwrap().folder, None);
}

#[test]
fn a_selection_is_one_argument() {
    let selected = "-- x\n\"y\" 'z' $FILE $$ *";
    let all = tool(&["$SELECTION", "-v"])
        .expand(|_| Ok(selected.to_string()))
        .unwrap();
    assert_eq!(all.arguments, [selected, "-v"]);
}

#[test]
fn a_missing_value_names_the_placeholder() {
    let t = tool(&["$FILE", "$SELECTION"]);
    let e = t
        .expand(|p| match p {
            Placeholder::Selection => Err("nothing is selected".into()),
            p => value(p),
        })
        .unwrap_err();
    assert_eq!(
        e,
        NotExpanded::Missing {
            placeholder: Placeholder::Selection,
            why: "nothing is selected".into()
        }
    );
    assert_eq!(Placeholder::Selection.to_string(), "$SELECTION");
}

#[test]
fn only_placeholders_that_are_used_are_asked_for() {
    let t = tool(&["$DATASOURCE_HOST", "$$FILE"]);
    assert!(t.uses(Placeholder::Host) && !t.uses(Placeholder::File));
    let only_host = |p| match p {
        Placeholder::Host => value(p),
        p => Err(format!("{p} was asked for")),
    };
    assert_eq!(t.expand(only_host).unwrap().arguments, ["db", "$FILE"]);
}

#[test]
fn check_refuses_what_cannot_run() {
    assert_eq!(tool(&["$FILE", "a b", ""]).check(&["Other"]), Ok(()));
    let with = |change: fn(&mut ExternalTool)| {
        let mut t = tool(&[]);
        change(&mut t);
        t.check(&["Format"])
    };
    assert_eq!(with(|t| t.name = "  ".into()), Err(ToolProblem::NoName));
    assert_eq!(
        with(|t| t.name = " format".into()),
        Err(ToolProblem::NameTaken)
    );
    assert_eq!(
        with(|t| t.program = " ".into()),
        Err(ToolProblem::NoProgram)
    );
    assert_eq!(
        with(|t| t.program = "/x/$FILE".into()),
        Err(ToolProblem::PlaceholderInProgram)
    );
    for text in ["a\0b", "a\nb", "a\rb"] {
        let mut t = tool(&["ok", text]);
        assert_eq!(t.check(&[]), Err(ToolProblem::ControlCharacter));
        t = tool(&[]);
        t.program = text.into();
        assert_eq!(t.check(&[]), Err(ToolProblem::ControlCharacter));
    }
    for (text, named) in [
        ("$HOME", "$HOME"),
        ("x$FILENAME.y", "$FILENAME"),
        ("${FILE", "${FILE"),
        ("${file}", "${file}"),
        ("5 $", "$"),
        ("$ x", "$"),
        ("$PASSWORD", "$PASSWORD"),
    ] {
        assert_eq!(
            tool(&[text]).check(&[]),
            Err(ToolProblem::Unknown(named.into())),
            "{text}"
        );
        let mut t = tool(&[]);
        t.folder = format!("/{text}");
        assert_eq!(t.check(&[]), Err(ToolProblem::Unknown(named.into())));
    }
}

#[test]
fn a_password_is_not_kept_in_a_tool() {
    for (arguments, at) in [
        (&["-v", "--password=x"][..], 1),
        (&["--password", "x"], 1),
        (&["--token=abc"], 0),
        (&["--api-key", "abc"], 1),
        (&["postgres://u:p@h/d"], 0),
    ] {
        assert_eq!(
            tool(arguments).check(&[]),
            Err(ToolProblem::Secret { argument: at }),
            "{arguments:?}"
        );
    }
    for fine in [
        &["--password", "--quiet"][..],
        &["--no-password", "x"],
        &["--password"],
        &["--password-file", "/x"],
        &["--token", "$SELECTION"],
        &["postgres://$DATASOURCE_USER@$DATASOURCE_HOST/$DATASOURCE_DB"],
    ] {
        assert_eq!(tool(fine).check(&[]), Ok(()), "{fine:?}");
    }
}

#[test]
fn a_folder_is_a_full_path_or_starts_with_a_placeholder() {
    let check = |folder: &str| {
        let mut t = tool(&[]);
        t.folder = folder.into();
        t.check(&[])
    };
    for fine in ["", "/x", "C:\\x", "c:/x", "\\\\server\\x", "$FILE_DIR/out"] {
        assert_eq!(check(fine), Ok(()), "{fine}");
    }
    for bad in ["out", "~/x", "C:x", "$$x"] {
        assert_eq!(check(bad), Err(ToolProblem::FolderNotFull), "{bad}");
    }
}

#[test]
fn what_is_shown_can_be_read_and_is_not_endless() {
    let t = tool(&["-i", "$FILE", "", "$SELECTION"]);
    let shown = t
        .expand(|p| match p {
            Placeholder::Selection => Ok("é".repeat(300)),
            p => value(p),
        })
        .unwrap()
        .shown;
    assert_eq!(
        shown,
        format!("lint -i \"/a b/it's.sql\" \"\" {}…", "é".repeat(200))
    );
    let lines = tool(&["$SELECTION"])
        .expand(|_| Ok("a\nb".into()))
        .unwrap()
        .shown;
    assert_eq!(lines, r#"lint "a\nb""#, "the log has it on one line");
}

proptest! {
    #[test]
    fn values_are_put_in_once(selected in ".*", before in "[a-z =]*") {
        let t = tool(&[&format!("{before}$SELECTION"), "last"]);
        let all = t.expand(|_| Ok(selected.clone())).unwrap().arguments;
        prop_assert_eq!(all, vec![format!("{before}{selected}"), "last".into()]);
    }

    #[test]
    fn a_checked_tool_always_expands(argument in ".*") {
        let t = tool(&[&argument]);
        if t.check(&[]).is_ok() {
            prop_assert!(t.expand(value).is_ok());
        }
    }
}
