use proptest::prelude::*;

use super::*;
use crate::workspace::check_secrets;

const DESIGN: &str = r#"format = 1

[[configuration]]
id = "5d0c0000-0000-4000-8000-000000000001"
name = "Monthly report"
file = "reports/monthly.sql"
source = "9a410000-0000-4000-8000-000000000002"
database = "shopdb"
schema = "sales"
transactions = "smart"
stop-on-error = true

[configuration.values]
month = "2026-12"
region = { null = true }
"#;

fn full_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

fn shared() -> RunConfig {
    RunConfig {
        id: Uuid::from_u128(1),
        name: "Report".into(),
        script: Script::Inside(RelPath::new("a.sql").unwrap()),
        source: SourceRef::Workspace(Uuid::from_u128(2)),
        workspace: None,
        database: None,
        schema: None,
        transactions: None,
        stop_on_error: true,
        values: BTreeMap::new(),
    }
}

fn read(text: &str, place: Place) -> (Vec<RunConfig>, Vec<String>) {
    RunConfigDoc::parse(text, place).unwrap().configs()
}

fn entry(rest: &str) -> String {
    format!(
        "[[configuration]]\nid = \"{}\"\nname = \"N\"\n{rest}",
        Uuid::from_u128(1)
    )
}

#[test]
fn the_file_from_the_design_reads_back() {
    let (all, notes) = read(DESIGN, Place::Workspace);
    assert_eq!(notes, Vec::<String>::new());
    let c = &all[0];
    assert_eq!(c.name, "Monthly report");
    assert_eq!(
        c.script,
        Script::Inside(RelPath::new("reports/monthly.sql").unwrap())
    );
    assert_eq!(
        (c.database.as_deref(), c.schema.as_deref()),
        (Some("shopdb"), Some("sales"))
    );
    assert_eq!(c.transactions, Some(TxMode::Smart));
    assert!(c.stop_on_error);
    assert_eq!(c.values["month"], Some("2026-12".to_string()));
    assert_eq!(c.values["region"], None);
    // Written again without a change, not a byte differs.
    let mut doc = RunConfigDoc::parse(DESIGN, Place::Workspace).unwrap();
    doc.set(c);
    assert_eq!(doc.to_text(), DESIGN);
}

#[test]
fn a_new_file_says_its_version() {
    let text = RunConfigDoc::new(Place::Workspace).to_text();
    assert_eq!(text, "format = 1\n");
    let text = RunConfigDoc::new(Place::Computer).to_text();
    assert_eq!(text, "version = 1\nneeds = \"0.10.0\"\n");
    let newer = |text, place| RunConfigDoc::parse(text, place).unwrap().is_newer();
    assert!(newer("format = 2", Place::Workspace) && newer("version = 2", Place::Computer));
    assert!(!newer("format = 1", Place::Workspace) && !newer("", Place::Computer));
}

#[test]
fn a_change_keeps_comments_unknown_keys_and_other_entries() {
    let text = format!(
        "# ours\n{DESIGN}\n# the second\n[[configuration]]\nid = \"{}\" # own\nname = \"B\"\n\
         file = \"b.sql\"\nsource = \"{}\"\ncolour = \"red\" # new in 0.12\n",
        Uuid::from_u128(7),
        Uuid::from_u128(2),
    );
    let mut doc = RunConfigDoc::parse(&text, Place::Workspace).unwrap();
    let mut b = doc.configs().0.remove(1);
    b.schema = Some("x".into());
    doc.set(&b);
    let after = doc.to_text();
    let (head, tail) = after.split_at(text.find("# the second").unwrap());
    assert!(text.starts_with(head), "{after}");
    assert!(tail.contains("colour = \"red\" # new in 0.12"), "{after}");
    assert!(tail.contains("# own"), "{after}");
    assert_eq!(doc.configs().0[1], b);
    doc.remove(b.id);
    assert_eq!(doc.configs().0.len(), 1);
    assert!(doc.to_text().starts_with(head.trim_end()));
}

#[test]
fn a_secret_value_somebody_wrote_by_hand_is_not_used() {
    let text = entry(&format!(
        "file = \"a.sql\"\nsource = \"{}\"\n[configuration.values]\napi_token = \"hush\"\nkey = \"hush\"\nx = \"1\"\n",
        Uuid::from_u128(2)
    ));
    let mut doc = RunConfigDoc::parse(&text, Place::Workspace).unwrap();
    let c = doc.configs().0.remove(0);
    assert_eq!(c.values.keys().collect::<Vec<_>>(), ["x"]);
    doc.set(&c);
    assert!(!doc.to_text().contains("hush"));
}

#[test]
fn the_value_of_a_parameter_called_key_is_not_written() {
    let mut c = shared();
    c.values.insert("key".into(), Some("hush".into()));
    let mut doc = RunConfigDoc::new(Place::Workspace);
    doc.set(&c);
    assert!(!doc.to_text().contains("hush"));
}

#[test]
fn an_empty_value_means_ask() {
    let text = entry(&format!(
        "file = \"a.sql\"\nsource = \"{}\"\n[configuration.values]\nmonth = \"\"\nn = 12\n",
        Uuid::from_u128(2)
    ));
    let (all, _) = read(&text, Place::Workspace);
    assert_eq!(
        all[0].values,
        BTreeMap::from([("n".into(), Some("12".into()))])
    );
    let mut doc = RunConfigDoc::new(Place::Workspace);
    let mut c = shared();
    c.values.insert("month".into(), Some(String::new()));
    doc.set(&c);
    assert!(!doc.to_text().contains("month"), "{}", doc.to_text());
}

#[test]
fn a_shared_entry_that_leaves_the_folder_is_left_out() {
    let source = format!("source = \"{}\"\n", Uuid::from_u128(2));
    let connection = format!(
        "connection = \"{}\"\nfile = \"a.sql\"\n",
        Uuid::from_u128(2)
    );
    for rest in [
        format!("{source}file = \"../x.sql\"\n"),
        format!("{source}file = \"/x.sql\"\n"),
        format!("{source}file = 'C:\\x.sql'\n"),
        format!("{source}file = \".\"\n"),
        format!("{source}workspace = \"{}\"\n", Uuid::from_u128(3)),
        connection,
        "file = \"a.sql\"\n".to_string(),
        "file = \"a.sql\"\nsource = \"x\"\n".to_string(),
        format!("{source}transactions = \"fast\"\n"),
        format!("{source}transactions = 1\n"),
        format!("{source}stop-on-error = \"no\"\n"),
    ] {
        let (all, notes) = read(&entry(&rest), Place::Workspace);
        assert!(all.is_empty(), "{rest}");
        assert_eq!(notes.len(), 1, "{rest}");
        assert!(notes[0].starts_with("N: left out"), "{}", notes[0]);
    }
}

#[test]
fn a_value_that_is_no_text_is_read_as_it_is_written_and_kept() {
    let values = "a = 1.50\nb = true\nc = 2026-12-26\nd = [1, 2]\n";
    let text = entry(&format!(
        "file = \"a.sql\"\nsource = \"{}\"\n[configuration.values]\n{values}",
        Uuid::from_u128(2)
    ));
    let mut doc = RunConfigDoc::parse(&text, Place::Workspace).unwrap();
    let mut c = doc.configs().0.remove(0);
    let want = [("a", "1.50"), ("b", "true"), ("c", "2026-12-26")];
    let want = want.map(|(n, v)| (n.to_string(), Some(v.to_string())));
    assert_eq!(c.values, BTreeMap::from(want));
    c.name = "Renamed".into();
    doc.set(&c);
    assert!(doc.to_text().ends_with(values), "{}", doc.to_text());
}

#[test]
fn an_entry_that_cannot_be_read_keeps_its_id_to_itself() {
    let id = "id = \"00000000-0000-0000-0000-000000000009\"";
    let source = format!("source = \"{}\"", Uuid::from_u128(2));
    let text = format!(
        "format = 1\n[[configuration]]\n{id}\nname = \"Bad\"\n{source}\nfile = \"../a.sql\"\n\
         [[configuration]]\n{id}\nname = \"Good\"\n{source}\nfile = \"a.sql\"\n"
    );
    // A change or a deletion by this id would hit the first one.
    let (all, notes) = read(&text, Place::Workspace);
    assert!(all.is_empty(), "{all:?}");
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[1].contains("the same id"), "{notes:?}");
}

#[test]
fn a_personal_file_needs_its_full_path() {
    let rest = format!("file = \"a.sql\"\nsource = \"{}\"\n", Uuid::from_u128(2));
    assert!(read(&entry(&rest), Place::Computer).0.is_empty());
}

#[test]
fn a_list_that_is_none_is_an_error_and_not_an_empty_file() {
    for text in [
        "configuration = 1",
        "configuration = [{ id = \"x\" }]",
        "[configuration]",
    ] {
        assert!(
            RunConfigDoc::parse(text, Place::Workspace).is_err(),
            "{text}"
        );
    }
    let e = RunConfigDoc::parse("a = 1\nb = = 2", Place::Computer).unwrap_err();
    assert_eq!(e.line, Some(2));
}

#[test]
fn of_two_entries_with_one_id_the_second_is_left_out() {
    let one = entry(&format!(
        "file = \"a.sql\"\nsource = \"{}\"\n",
        Uuid::from_u128(2)
    ));
    let (all, notes) = read(
        &format!("{one}{}", one.replace("a.sql", "b.sql")),
        Place::Workspace,
    );
    assert_eq!(all.len(), 1);
    assert_eq!(
        all[0].script,
        Script::Inside(RelPath::new("a.sql").unwrap())
    );
    assert!(notes[0].contains("same id"), "{notes:?}");
    // With an id of its own but the same name it is there, and said.
    let two = one.replace(
        &Uuid::from_u128(1).to_string(),
        &Uuid::from_u128(9).to_string(),
    );
    let (all, notes) = read(&format!("{one}{two}"), Place::Workspace);
    assert_eq!((all.len(), notes.len()), (2, 1));
}

#[test]
fn what_a_configuration_may_not_hold() {
    let ok = shared();
    assert_eq!(
        ok.check(Place::Workspace, std::slice::from_ref(&ok)),
        Ok(())
    );
    let with = |change: &dyn Fn(&mut RunConfig)| {
        let mut c = shared();
        change(&mut c);
        c
    };
    let at = |place, c: RunConfig| c.check(place, &[]);
    let (w, c) = (Place::Workspace, Place::Computer);
    assert_eq!(at(w, with(&|c| c.name = " ".into())), Err(Unfit::NoName));
    let other = with(&|c| c.id = Uuid::from_u128(5));
    assert_eq!(ok.check(w, &[other]), Err(Unfit::NameTaken));
    assert_eq!(
        at(c, with(&|c| c.script = Script::Gone)),
        Err(Unfit::NoScript)
    );
    let file = with(&|c| c.script = Script::File(full_path("a.sql")));
    assert_eq!(at(w, file.clone()), Err(Unfit::ScriptOutside));
    assert_eq!(at(c, file), Ok(()));
    let own = with(&|c| c.source = SourceRef::Computer(Uuid::from_u128(2)));
    assert_eq!(at(w, own), Err(Unfit::SourceNotShared));
    for value in [
        "postgres://u:pw@h/d",
        "host=a password=b",
        "AKIAABCDEFGHIJKLMNOP",
    ] {
        let c = with(&|c| {
            c.values.insert("url".into(), Some(value.into()));
        });
        for place in [Place::Workspace, Place::Computer] {
            let e = c.check(place, &[]).unwrap_err();
            assert_eq!(e, Unfit::SecretValue("url".into()));
            assert!(!e.to_string().contains(value));
        }
    }
}

#[test]
fn a_console_of_an_older_build_is_no_script() {
    let source = format!("connection = \"{}\"\n", Uuid::from_u128(2));
    let text = entry(&format!("# mine\nconsole = 3\nlater = 1\n{source}"));
    let (all, notes) = read(&text, Place::Computer);
    assert_eq!(notes, Vec::<String>::new());
    assert_eq!(all[0].script, Script::Gone);
    let mut now = all[0].clone();
    now.script = Script::File(full_path("a.sql"));
    let mut doc = RunConfigDoc::parse(&text, Place::Computer).unwrap();
    doc.set(&now);
    let text = doc.to_text();
    assert!(!text.contains("console"), "{text}");
    assert!(text.contains("later = 1"), "{text}");
    assert_eq!(read(&text, Place::Computer).0, [now]);
}

#[test]
fn a_name_becomes_file_names() {
    let first = |name: &str| script_file_names(name).next().unwrap();
    let some: Vec<String> = script_file_names("test_query").take(3).collect();
    assert_eq!(
        some,
        ["test_query.sql", "test_query-2.sql", "test_query-3.sql"]
    );
    for (name, file) in [
        ("Monthly report", "Monthly report.sql"),
        ("a/b: c", "a-b- c.sql"),
        (".hidden", "hidden.sql"),
        (" ends. ", "ends.sql"),
        ("report.sql", "report.sql"),
        ("v1.2", "v1.2.sql"),
        ("???", "script.sql"),
        ("", "script.sql"),
        ("con", "_con.sql"),
        ("NUL.x", "_NUL.x.sql"),
        ("lpt1", "_lpt1.sql"),
        ("Отчёт", "Отчёт.sql"),
    ] {
        assert_eq!(first(name), file, "{name}");
    }
}

#[test]
fn auto_commit_becomes_smart_only_for_a_shared_one_on_production() {
    use Place::{Computer, Workspace};
    use TxMode::{Auto, Manual, Smart};
    assert_eq!(run_mode(Some(Auto), Workspace, true), (Smart, true));
    assert_eq!(run_mode(Some(Auto), Workspace, false), (Auto, false));
    assert_eq!(run_mode(Some(Auto), Computer, true), (Auto, false));
    assert_eq!(run_mode(None, Workspace, true), (Smart, false));
    assert_eq!(run_mode(None, Computer, false), (Auto, false));
    assert_eq!(run_mode(Some(Manual), Workspace, true), (Manual, false));
}

#[test]
fn a_shared_one_cannot_go_on_after_an_error_on_production() {
    use Place::{Computer, Workspace};
    for (chosen, place, production, stops) in [
        (false, Workspace, true, true),
        (false, Workspace, false, false),
        (false, Computer, true, false),
        (true, Computer, false, true),
    ] {
        assert_eq!(stops_on_error(chosen, place, production), stops);
    }
}

fn some_text() -> impl Strategy<Value = String> {
    prop_oneof!["[a-z?$:.\"' ={}\\[\\]#0-9_-]{1,8}", "\\PC{1,12}", ".{1,6}"]
}

prop_compose! {
    fn a_config(place: Place)(
        (id, source, workspace) in (any::<u128>(), any::<u128>(), any::<Option<u128>>()),
        name in "[^ \\t\\r\\n\\pC\\pZ](\\PC{0,10}[^\\pC\\pZ])?",
        file in "[a-z]{1,8}(/[\\p{L} ]{1,6}[a-z])?\\.sql",
        kind in 0..4,
        database in proptest::option::of(some_text()),
        schema in proptest::option::of(some_text()),
        mode in proptest::sample::select(vec![
            None, Some(TxMode::Auto), Some(TxMode::Manual), Some(TxMode::Smart)
        ]),
        stop_on_error in any::<bool>(),
        values in proptest::collection::btree_map(
            some_text(), proptest::option::of(some_text()), 0..5
        ),
    ) -> RunConfig {
        let personal = place == Place::Computer;
        RunConfig {
            id: Uuid::from_u128(id),
            name,
            script: match kind {
                0 => Script::Gone,
                _ if personal => Script::File(full_path(&file)),
                _ => Script::Inside(RelPath::new(&file).unwrap()),
            },
            source: if personal && kind % 2 == 0 {
                SourceRef::Computer(Uuid::from_u128(source))
            } else {
                SourceRef::Workspace(Uuid::from_u128(source))
            },
            workspace: workspace.filter(|_| personal).map(Uuid::from_u128),
            database,
            schema,
            transactions: mode,
            stop_on_error,
            values: values
                .into_iter()
                .filter(|(n, _)| !crate::workspace::is_secret_parameter(n))
                .collect(),
        }
    }
}

proptest! {
    #[test]
    fn every_configuration_survives_a_round_trip(
        a in a_config(Place::Workspace),
        mut b in a_config(Place::Workspace),
        c in a_config(Place::Computer),
    ) {
        let mut doc = RunConfigDoc::new(Place::Workspace);
        doc.set(&a);
        // Over the first one, over text that has been read, and beside it.
        let other = b.clone();
        b.id = a.id;
        doc = RunConfigDoc::parse(&doc.to_text(), Place::Workspace).unwrap();
        doc.set(&b);
        doc.set(&other);
        let doc = RunConfigDoc::parse(&doc.to_text(), Place::Workspace).unwrap();
        let want = if other.id == b.id { vec![other] } else { vec![b, other] };
        prop_assert_eq!(doc.configs().0, want);
        let mut doc = RunConfigDoc::new(Place::Computer);
        doc.set(&c);
        let doc = RunConfigDoc::parse(&doc.to_text(), Place::Computer).unwrap();
        prop_assert_eq!(doc.configs().0, vec![c]);
    }

    #[test]
    fn a_file_name_is_one_any_system_takes(name in "(\\PC|[./\\\\:*?\"<>|\t\n]){0,300}") {
        for file in script_file_names(&name).take(2) {
            prop_assert!(file.ends_with(".sql") && file.len() <= 255, "{}", file);
            prop_assert!(!file.starts_with(['.', ' ']), "{}", file);
            let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
            prop_assert!(!file.contains(bad), "{}", file);
            prop_assert!(RelPath::new(&file).is_some(), "{}", file);
        }
    }

    #[test]
    fn a_secret_name_or_its_value_never_reaches_the_text(
        before in "[a-z_]{0,5}",
        word in proptest::sample::select(vec![
            "password", "PASSWD", "secret", "Token", "api_key", "apikey", "private_key", "credential",
        ]),
        value in "zq[A-Z0-9]{8}",
    ) {
        let name = format!("{before}{word}");
        let mut c = shared();
        c.values.insert(name.clone(), Some(value.clone()));
        let mut doc = RunConfigDoc::new(Place::Workspace);
        doc.set(&c);
        let text = doc.to_text();
        prop_assert!(!text.contains(&name) && !text.contains(&value), "{}", text);
        prop_assert_eq!(check_secrets("run.toml", &text), Ok(()));
    }
}
