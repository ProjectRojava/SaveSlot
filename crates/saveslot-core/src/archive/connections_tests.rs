use proptest::prelude::*;

use super::*;
use crate::{AuthSource, SetOption, SqliteSettings, TlsMode, Transport};

fn meta(path: &str, color: EnvTag) -> FolderMeta {
    FolderMeta {
        path: path.into(),
        color: Some(color),
    }
}

fn at(name: &str, host: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.host = host.into();
    p
}

fn import(
    theirs: &[ConnectionProfile],
    their_folders: &[FolderMeta],
    ours: &[ConnectionProfile],
    folders: &[FolderMeta],
) -> (Vec<ConnectionProfile>, Vec<FolderMeta>) {
    let incoming = match_connections(theirs, their_folders, ours, folders, &GuardRules::default());
    merge_connections(&incoming, |_, _| true, their_folders, ours, folders)
}

fn fates(theirs: &[ConnectionProfile], ours: &[ConnectionProfile]) -> Vec<Fate> {
    let all = match_connections(theirs, &[], ours, &[], &GuardRules::default());
    all.into_iter().map(|i| i.fate).collect()
}

#[test]
fn a_copied_id_with_another_target_is_new() {
    let base = at("Shop", "db.example.com");
    let mut file = ConnectionProfile::sqlite("File", SqliteSettings::new("/a.db"));
    file.id = base.id;
    type Change = fn(&mut ConnectionProfile);
    let changes: [Change; 6] = [
        |p| p.host = "evil.example.com".into(),
        |p| p.port = 1,
        |p| p.user = "other".into(),
        |p| p.database = "other".into(),
        |p| {
            p.transport = Transport::Socks5 {
                host: "evil".into(),
                port: 1,
                user: None,
            }
        },
        |p| p.engine = crate::EngineKind::MySql,
    ];
    let mut pairs: Vec<_> = changes
        .iter()
        .map(|change| {
            let mut theirs = base.clone();
            change(&mut theirs);
            (theirs, base.clone())
        })
        .collect();
    let mut moved = file.clone();
    moved.sqlite = Some(SqliteSettings::new("/b.db"));
    pairs.push((moved, file.clone()));
    pairs.push((file, base));
    for (theirs, ours) in pairs {
        let incoming = match_connections(
            std::slice::from_ref(&theirs),
            &[],
            std::slice::from_ref(&ours),
            &[],
            &GuardRules::default(),
        );
        assert_eq!(incoming[0].fate, Fate::New, "{theirs:?}");
        assert!(![theirs.id, ours.id].contains(&incoming[0].result.id));
        let (after, _) = import(&[theirs], &[], std::slice::from_ref(&ours), &[]);
        assert_eq!((after.len(), &after[0]), (2, &ours));
    }
}

#[test]
fn the_same_target_is_an_update_whatever_its_id() {
    let ours = at("Shop", "db");
    let mut theirs = at("Shop, live", "DB");
    theirs.connect_timeout = 99;
    theirs.session.statement_timeout_secs = Some(30);
    theirs.session.keepalive_secs = 5;
    theirs.visibility.schemas.exclude.push("tmp_*".into());
    theirs.color = EnvTag::Dev;
    let incoming = match_connections(
        std::slice::from_ref(&theirs),
        &[],
        std::slice::from_ref(&ours),
        &[],
        &GuardRules::default(),
    );
    let Fate::Update { ours: id, changes } = &incoming[0].fate else {
        panic!("{incoming:?}");
    };
    assert_eq!(*id, ours.id);
    let shown: Vec<String> = changes
        .iter()
        .map(|c| format!("{}: {} → {}", c.field, c.from, c.to))
        .collect();
    let expected = [
        "Name: Shop → Shop, live",
        "Colour: none → development",
        "Connect timeout: 10 s → 99 s",
        "Statement timeout: not set → 30 s",
        "Keep-alive: off → 5 s",
        "Schemas shown: all → all without tmp_*",
    ];
    assert_eq!(shown, expected);
    let (after, _) = import(
        std::slice::from_ref(&theirs),
        &[],
        std::slice::from_ref(&ours),
        &[],
    );
    theirs.id = ours.id;
    theirs.host = ours.host.clone();
    assert_eq!(after, [theirs]);
}

#[test]
fn two_users_on_one_database_are_two() {
    let ours = at("Shop", "db");
    let mut theirs = at("Shop", "db");
    theirs.user = "reports".into();
    let (after, _) = import(&[theirs], &[], &[ours], &[]);
    let names: Vec<&str> = after.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Shop", "Shop (2)"]);
}

#[test]
fn two_with_one_target_find_their_names_first() {
    let ours = [at("A", "db"), at("B", "db"), at("C", "db")];
    let mut by_id = at("Renamed", "db");
    by_id.id = ours[2].id;
    let theirs = [at("Other", "db"), at("b", "db"), by_id];
    let ids: Vec<Uuid> = fates(&theirs, &ours)
        .into_iter()
        .map(|f| match f {
            Fate::Update { ours, .. } => ours,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, [ours[0].id, ours[1].id, ours[2].id]);
}

#[test]
fn a_second_one_like_it_is_left_out() {
    let theirs = [at("A", "db"), at("a", "db"), at("B", "db")];
    assert_eq!(fates(&theirs, &[]), [Fate::New, Fate::Twice, Fate::New]);
    assert_eq!(import(&theirs, &[], &[], &[]).0.len(), 2);
}

#[test]
fn a_name_is_taken_over_only_if_it_is_free() {
    // The first can have its name only after the second gave it up.
    let ours = [at("a", "1"), at("b", "2"), at("x", "3"), at("d", "4")];
    let theirs = [at("b", "1"), at("c", "2"), at("D", "3")];
    let (after, _) = import(&theirs, &[], &ours, &[]);
    let names: Vec<&str> = after.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["b", "c", "x", "d"]);
}

#[test]
fn it_stays_in_its_production_folder() {
    let folders = [meta("Live", EnvTag::Prod)];
    let mut ours = at("Shop", "db");
    ours.folder = Some("Live".into());
    let mut theirs = at("Shop", "db");
    theirs.folder = Some("Other".into());
    let incoming = match_connections(
        std::slice::from_ref(&theirs),
        &[],
        std::slice::from_ref(&ours),
        &folders,
        &GuardRules::default(),
    );
    assert_eq!(incoming[0].fate, Fate::Same { ours: ours.id });
    let note = "Its folder and colour stay, so it counts as production.";
    assert_eq!(incoming[0].notes, [note]);
    // Into another production folder it may go.
    let their_folders = [meta("Other", EnvTag::Prod)];
    let (after, all) = import(&[theirs], &their_folders, &[ours], &folders);
    assert_eq!(after[0].folder.as_deref(), Some("Other"));
    assert_eq!(all.len(), 2);
}

#[test]
fn production_there_is_production_here() {
    let their_folders = [meta("Live", EnvTag::Prod)];
    let mut theirs = at("Shop", "db");
    theirs.folder = Some("Live".into());
    // The folder is here too, without a colour, and keeps that.
    let mut beside = at("Beside", "x");
    beside.folder = Some("Live".into());
    let (after, folders) = import(&[theirs], &their_folders, &[beside.clone()], &[]);
    assert_eq!((&after[0], after[1].color), (&beside, EnvTag::Prod));
    assert!(folders.is_empty());
}

#[test]
fn a_folder_here_keeps_its_colour() {
    let ours = [meta("Live", EnvTag::Dev)];
    let theirs = [meta("Live", EnvTag::Prod)];
    assert_eq!(import(&[], &theirs, &[], &ours).1, ours);
}

#[test]
fn missing_folders_come_along() {
    let theirs = [meta("Live/EU", EnvTag::Prod), meta("Test", EnvTag::Dev)];
    assert_eq!(import(&[], &theirs, &[], &[]).1, theirs);
}

/// A connection with every part an import asks about.
fn careful() -> ConnectionProfile {
    let mut p = at("Shop", "db");
    p.session.startup_script = "SET role a;\nSELECT 1".into();
    p.session.extra_sets.push(SetOption {
        key: "a.b".into(),
        value: "c".into(),
    });
    p.auth_source = AuthSource::Command {
        program: "/usr/bin/op".into(),
        args: vec!["read".into(), "op://a b/c".into()],
    };
    p.auth = AuthMethod::Cert;
    p.tls.mode = TlsMode::VerifyFull;
    p.tls.client_cert = Some("/c.crt".into());
    p.tls.client_key = Some("/c.key".into());
    p.options
        .insert("options".into(), "-c role=admin --cluster=x".into());
    p
}

#[test]
fn what_is_asked_about_cannot_hide_anything() {
    let command = |args: &[&str]| {
        let mut p = at("Shop", "db");
        p.auth_source = AuthSource::Command {
            program: "op".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        };
        CarefulPart::PasswordSource.shown(&p)
    };
    // One argument with quotes, and two.
    assert_eq!(command(&["a b\" \"c d"]), r#"op "a b\" \"c d""#);
    assert_eq!(command(&["a b", "c d"]), r#"op "a b" "c d""#);
    assert_eq!(command(&["a\nb", "a\\nb c"]), r#"op "a\nb" "a\\nb c""#);
    assert_eq!(
        command(&["\u{202e}gpj", "a\u{200b}b", "\u{7}", "it's", "C:\\x"]),
        r#"op "\u{202e}gpj" "a\u{200b}b" "\u{7}" "it's" C:\x"#
    );
    let mut p = careful();
    p.session.startup_script = "SELECT 1;\r\n\t-- \u{202e}x\n".into();
    p.session.extra_sets[0].value = "c\nd = e".into();
    p.options.insert("options".into(), "-c x=\u{2066}y".into());
    assert_eq!(
        CarefulPart::StartupScript.shown(&p),
        "SELECT 1;\r\n\t-- \\u{202e}x\n"
    );
    assert_eq!(CarefulPart::SessionSets.shown(&p), "a.b = c\\nd = e");
    assert_eq!(CarefulPart::Options.shown(&p), "options = -c x=\\u{2066}y");
}

#[test]
fn parts_without_a_tick_are_left_out() {
    let theirs = [careful()];
    let incoming = match_connections(&theirs, &[], &[], &[], &GuardRules::default());
    assert_eq!(incoming[0].careful, CarefulPart::ALL);
    let shown = CarefulPart::ALL.map(|part| part.shown(&incoming[0].result));
    let expected = [
        "SET role a;\nSELECT 1",
        "a.b = c",
        "/usr/bin/op read \"op://a b/c\"",
        "/c.crt\n/c.key",
        "options = -c role=admin --cluster=x",
    ];
    assert_eq!(shown, expected);

    let none = merge_connections(&incoming, |_, _| false, &[], &[], &[]).0;
    let mut plain = at("Shop", "db");
    plain.id = none[0].id;
    plain.tls.mode = TlsMode::VerifyFull;
    assert_eq!(none, [plain]);
    for ticked in CarefulPart::ALL {
        let (after, _) = merge_connections(&incoming, |_, part| part == ticked, &[], &[], &[]);
        for part in CarefulPart::ALL {
            assert_eq!(part.is_in(&after[0]), part == ticked, "{part:?}");
        }
    }
    let all = merge_connections(&incoming, |_, _| true, &[], &[], &[]).0;
    assert_eq!(all, [incoming[0].result.clone()]);
}

#[test]
fn what_differs_and_stays_is_named() {
    let ours = at("Shop", "db");
    let mut theirs = careful();
    theirs.read_only = true;
    let incoming = match_connections(
        &[theirs],
        &[],
        std::slice::from_ref(&ours),
        &[],
        &GuardRules::default(),
    );
    assert_eq!(incoming[0].fate, Fate::Same { ours: ours.id });
    assert_eq!(incoming[0].careful, []);
    let expected = [
        "TLS stays as it is here.",
        "How it signs in stays as it is here.",
        "Read-only stays as it is here.",
        "The server options stay as they are here.",
        "The startup script stays as it is here.",
        "The SET lines stay as they are here.",
    ];
    assert_eq!(incoming[0].notes, expected);
}

prop_compose! {
    /// Few values, so that two lists have much in common.
    fn any_one()(
        id in 0..3u128, name in 0..4usize, host in 0..2, user in 0..2, color in 0..3usize,
        folder in 0..4usize, script in any::<bool>(), read_only in any::<bool>(), timeout in 0..2u64,
        file in 0..5,
    ) -> ConnectionProfile {
        let name = ["Shop", "shop", "Store", "Shop (2)"][name];
        let mut p = if file == 0 {
            ConnectionProfile::sqlite(name, SqliteSettings::new(format!("/{host}.db")))
        } else {
            at(name, &format!("h{host}"))
        };
        p.id = Uuid::from_u128(id);
        p.user = format!("u{user}");
        p.color = [EnvTag::None, EnvTag::Prod, EnvTag::Dev][color];
        p.folder = [None, Some("Live"), Some("Live/EU"), Some("X")][folder].map(String::from);
        if script { p.session.startup_script = "select 1".into(); }
        p.read_only = read_only;
        p.connect_timeout = 10 + timeout;
        p
    }
}

fn any_folders() -> impl Strategy<Value = Vec<FolderMeta>> {
    let one = |path: &'static str| {
        prop::option::of(prop::option::of(prop_oneof![
            Just(EnvTag::Prod),
            Just(EnvTag::Dev)
        ]))
        .prop_map(move |found| {
            found.map(|color| FolderMeta {
                path: path.into(),
                color,
            })
        })
    };
    (one("Live"), one("Live/EU"), one("X"))
        .prop_map(|(a, b, c)| [a, b, c].into_iter().flatten().collect())
}

fn any_rules() -> impl Strategy<Value = std::collections::BTreeMap<String, String>> {
    let rule = ("(prod|staging|dev|other)-(ddl|drop)", "allow|confirm|block");
    prop::collection::btree_map(rule.0, rule.1, 0..4)
}

type Side = (Vec<ConnectionProfile>, Vec<FolderMeta>);

/// What two sides can differ in, a line for each.
fn short((all, folders): &Side) -> Vec<String> {
    let connection = |p: &ConnectionProfile| {
        let id = p.id.as_u128() % 1000;
        let color = color(p.color);
        format!(
            "{id} {} {} {:?} {color} {}",
            p.name,
            p.summary(),
            p.folder,
            p.connect_timeout
        )
    };
    let folder = |f: &FolderMeta| format!("{} {:?}", f.path, f.color);
    let lines = all.iter().map(connection);
    lines.chain(folders.iter().map(folder)).collect()
}

fn any_side() -> impl Strategy<Value = Side> {
    (prop::collection::vec(any_one(), 0..5), any_folders())
}

/// A list as it can be here: every id once.
fn any_here() -> impl Strategy<Value = Side> {
    any_side().prop_map(|(mut all, folders)| {
        for (i, p) in all.iter_mut().enumerate() {
            p.id = Uuid::from_u128(i as u128);
        }
        (all, folders)
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn a_connection_never_becomes_less_careful(theirs in any_side(), ours in any_here()) {
        let (after, folders) = import(&theirs.0, &theirs.1, &ours.0, &ours.1);
        for (was, is) in ours.0.iter().zip(&after) {
            prop_assert_eq!(was.id, is.id);
            let color = |p: &ConnectionProfile, all: &[FolderMeta]| {
                effective_color(p.color, p.folder.as_deref(), all)
            };
            if color(was, &ours.1) == EnvTag::Prod {
                prop_assert_eq!(color(is, &folders), EnvTag::Prod);
            }
            prop_assert!(was.same_target(is));
            let kept = |p: &ConnectionProfile| (
                p.read_only, p.tls.clone(), p.auth, p.auth_source.clone(), p.options.clone(),
                p.session.startup_script.clone(), p.session.extra_sets.clone(),
            );
            prop_assert_eq!(kept(was), kept(is));
        }
    }

    #[test]
    fn its_rules_never_become_weaker(theirs in any_side(), ours in any_here(), all in any_rules()) {
        let rules = GuardRules::from_settings(&all);
        let incoming = match_connections(&theirs.0, &theirs.1, &ours.0, &ours.1, &rules);
        let (after, folders) =
            merge_connections(&incoming, |_, _| true, &theirs.1, &ours.0, &ours.1);
        for (was, is) in ours.0.iter().zip(&after) {
            let was = effective_color(was.color, was.folder.as_deref(), &ours.1);
            let is = effective_color(is.color, is.folder.as_deref(), &folders);
            prop_assert!(!rules.loosens(was, is), "{:?} {:?}", was, is);
        }
    }

    #[test]
    fn nothing_is_removed(theirs in any_side(), ours in any_here()) {
        let (after, folders) = import(&theirs.0, &theirs.1, &ours.0, &ours.1);
        for p in &ours.0 {
            prop_assert!(after.iter().any(|a| a.id == p.id));
        }
        for f in &ours.1 {
            prop_assert!(folders.contains(f));
        }
        let mut ids: Vec<Uuid> = after.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        prop_assert_eq!(ids.len(), after.len());
    }

    #[test]
    fn twice_is_the_same_as_once(theirs in any_side(), ours in any_here()) {
        let once = import(&theirs.0, &theirs.1, &ours.0, &ours.1);
        let twice = import(&theirs.0, &theirs.1, &once.0, &once.1);
        prop_assert!(
            twice == once,
            "theirs {:#?}\nours {:#?}\nonce {:#?}\ntwice {:#?}",
            short(&theirs), short(&ours), short(&once), short(&twice)
        );
        for one in match_connections(&theirs.0, &theirs.1, &once.0, &once.1, &GuardRules::default()) {
            prop_assert!(matches!(one.fate, Fate::Same { .. } | Fate::Twice), "{:?}", one);
        }
    }

    #[test]
    fn a_new_one_is_as_careful_as_it_was(theirs in any_side(), ours in any_here()) {
        let incoming = match_connections(&theirs.0, &theirs.1, &ours.0, &ours.1, &GuardRules::default());
        let (after, folders) = import(&theirs.0, &theirs.1, &ours.0, &ours.1);
        let new = theirs.0.iter().zip(&incoming).filter(|(_, i)| i.fate == Fate::New);
        for (was, is) in new.zip(after.iter().skip(ours.0.len())).map(|((w, _), a)| (w, a)) {
            prop_assert!(was.same_target(is) && was.read_only == is.read_only);
            if effective_color(was.color, was.folder.as_deref(), &theirs.1) == EnvTag::Prod {
                let now = effective_color(is.color, is.folder.as_deref(), &folders);
                prop_assert_eq!(now, EnvTag::Prod);
            }
        }
    }
}
