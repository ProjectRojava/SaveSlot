use super::super::{Address, Caution, Refusal, State, Target};
use super::*;
use crate::{AuthMethod, AuthSource, EngineKind, SqliteSettings};

fn found(name: &str, host: &str, user: &str) -> Found {
    let address = Address {
        host: host.into(),
        user: Some(user.into()),
        ..Address::default()
    };
    Found::new(name, Target::of(EngineKind::Postgres), address)
}

fn file(name: &str, path: &str) -> Found {
    let address = Address {
        file: Some(path.into()),
        ..Address::default()
    };
    Found::new(name, Target::of(EngineKind::Sqlite), address)
}

/// The verdicts on `found`, as first shown.
fn verdicts(found: &[Found], existing: &[&ConnectionProfile]) -> Vec<Verdict> {
    review(found, &first_choices(found), existing, false)
}

fn names(found: &[Found], existing: &[&ConnectionProfile]) -> Vec<String> {
    chosen(found, &first_choices(found), existing, false)
        .into_iter()
        .map(|p| p.name)
        .collect()
}

#[test]
fn only_what_is_ready_starts_ticked() {
    let mut tunnel = found("B", "b", "u");
    tunnel.state = State::Unticked(Caution::SshTunnel);
    let mut refused = found("C", "c", "u");
    refused.state = State::Refused(Refusal::NoAddress);
    let all = [found("A", "a", "u"), tunnel, refused];
    let choices = first_choices(&all);
    assert_eq!(
        choices.iter().map(|c| c.ticked).collect::<Vec<_>>(),
        [true, false, false]
    );
    assert_eq!(choices[0].user, "u");
    let verdicts = review(&all, &choices, &[], false);
    assert_eq!(verdicts, [Verdict::Ready, Verdict::Ready, Verdict::Refused]);
}

#[test]
fn a_target_the_user_has_cannot_be_imported() {
    let mine = found("Mine", "H ", "u").profile;
    let all = [found("Theirs", "h", "u")];
    assert_eq!(verdicts(&all, &[&mine]), [Verdict::Have("Mine".into())]);
    assert!(names(&all, &[&mine]).is_empty());
}

#[test]
fn two_rows_with_one_target_only_the_first_ticked_one_counts() {
    let all = [found("A", "h", "u"), found("B", "h", "u")];
    let mut choices = first_choices(&all);
    assert_eq!(
        review(&all, &choices, &[], false),
        [Verdict::Ready, Verdict::SameAs(0)]
    );
    choices[0].ticked = false;
    assert_eq!(
        review(&all, &choices, &[], false),
        [Verdict::Ready, Verdict::Ready]
    );
}

/// A tick on a row that is not imported must not hold back the one that could be.
#[test]
fn a_row_that_cannot_be_imported_holds_back_no_other() {
    let mut refused = found("A", "h", "u");
    refused.state = State::Refused(Refusal::NoAddress);
    let all = [refused, found("B", "h", "u")];
    let choices = vec![
        Choice {
            ticked: true,
            user: "u".into()
        };
        2
    ];
    assert_eq!(
        review(&all, &choices, &[], false),
        [Verdict::Refused, Verdict::Ready]
    );
}

#[test]
fn users_decide_what_is_the_same() {
    let all = [found("A", "h", ""), found("B", "h", "")];
    let with = |a: &str, b: &str| {
        let choices = [a, b].map(|user| Choice {
            ticked: true,
            user: user.into(),
        });
        review(&all, &choices, &[], false)
    };
    assert_eq!(with("", " "), [Verdict::NeedsUser, Verdict::NeedsUser]);
    assert_eq!(with("app", " app "), [Verdict::Ready, Verdict::SameAs(0)]);
    assert_eq!(with("app", "admin"), [Verdict::Ready, Verdict::Ready]);
}

#[test]
fn sqlite_needs_no_user() {
    let all = [file("A", "/a.db"), file("B", "/a.db")];
    assert_eq!(verdicts(&all, &[]), [Verdict::Ready, Verdict::SameAs(0)]);
    let mine = ConnectionProfile::sqlite("Mine", SqliteSettings::new("/a.db"));
    assert_eq!(
        verdicts(&all[..1], &[&mine]),
        [Verdict::Have("Mine".into())]
    );
}

#[test]
fn a_taken_name_gets_a_number() {
    let mine = found("shop", "x", "u").profile;
    let all = [
        found("Shop", "a", "u"),
        found("Shop", "b", "u"),
        found("SHOP (2)", "c", "u"),
        found("Other", "d", "u"),
    ];
    assert_eq!(
        names(&all, &[&mine]),
        ["Shop (2)", "Shop (3)", "SHOP (2) (2)", "Other"]
    );
}

#[test]
fn a_workspace_refuses_what_it_cannot_share() {
    let mut one = found("A", "h", "u");
    one.profile.tls.client_cert = Some("/c.pem".into());
    one.profile.tls.client_key = Some("/c.key".into());
    let all = [one];
    let choices = first_choices(&all);
    let shared = review(&all, &choices, &[], true);
    assert!(
        matches!(&shared[..], [Verdict::NotShareable(what)] if !what.is_empty()),
        "{shared:?}"
    );
    assert!(chosen(&all, &choices, &[], true).is_empty());
    assert_eq!(review(&all, &choices, &[], false), [Verdict::Ready]);
}

#[test]
fn chosen_leaves_out_what_is_not_ready() {
    let mut refused = found("C", "c", "u");
    refused.state = State::Refused(Refusal::NoAddress);
    let all = [
        found("A", "a", ""),
        found("B", "b", "u"),
        refused,
        found("D", "d", "u"),
    ];
    let mut choices = first_choices(&all);
    choices[2].ticked = true;
    choices[3].ticked = false;
    let names: Vec<_> = chosen(&all, &choices, &[], false)
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["B"]);
}

#[test]
fn every_import_has_a_new_id_and_the_keychain() {
    let all = [found("A", "h", "")];
    let choices = [Choice {
        ticked: true,
        user: " app ".into(),
    }];
    let import = || chosen(&all, &choices, &[], false).remove(0);
    let (first, second) = (import(), import());
    assert_ne!(first.id, second.id);
    assert_ne!(first.id, all[0].profile.id);
    assert_eq!(first.user, "app");
    assert_eq!(
        (first.auth, first.auth_source),
        (AuthMethod::Password, AuthSource::Keychain)
    );
}
