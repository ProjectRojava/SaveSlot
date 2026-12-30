//! Which connection of an archive is which one here, and what an import makes of it (ADR-105).
//!
//! A saved password belongs to a connection's id, so an id alone proves nothing: a connection is
//! the same only if it reaches the same database as the same user. One here never becomes less
//! careful than it was.

use std::collections::BTreeSet;

use uuid::Uuid;

use crate::careful::CarefulPart;
use crate::folders::{all_paths, effective_color};
use crate::foreign::free_name;
use crate::visibility::PatternList;
use crate::{AuthMethod, ConnectionProfile, EnvTag, FolderMeta, GuardRules};

/// A connection of an archive beside those here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    /// The connection as it will be here: one that is new with an id of its own and with every
    /// careful part, one that is here with what changes.
    pub result: ConnectionProfile,
    pub fate: Fate,
    /// To be ticked one by one; only a new connection has any.
    pub careful: Vec<CarefulPart>,
    /// What is not taken over, in sentences.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    New,
    Update {
        ours: Uuid,
        changes: Vec<FieldChange>,
    },
    Same {
        ours: Uuid,
    },
    /// One before it has the same name and target.
    Twice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub field: &'static str,
    pub from: String,
    pub to: String,
}

fn same_target(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
    // PostgreSQL and CockroachDB are one driver, and so are MySQL and MariaDB.
    a.engine.is_mysql_family() == b.engine.is_mysql_family() && a.same_target(b)
}

fn same_name(a: &ConnectionProfile, b: &ConnectionProfile) -> bool {
    a.name.to_lowercase() == b.name.to_lowercase()
}

/// For each of `theirs` the place of the one in `ours` that it is, each of those once.
fn matches(theirs: &[&ConnectionProfile], ours: &[ConnectionProfile]) -> Vec<Option<usize>> {
    let mut found = vec![None; theirs.len()];
    let mut used = BTreeSet::new();
    let rounds: [fn(&ConnectionProfile, &ConnectionProfile) -> bool; 3] =
        [|a, b| a.id == b.id, same_name, |_, _| true];
    for fits in rounds {
        for (theirs, found) in theirs.iter().zip(&mut found) {
            if found.is_some() {
                continue;
            }
            *found = ours
                .iter()
                .enumerate()
                .position(|(i, o)| !used.contains(&i) && same_target(theirs, o) && fits(theirs, o));
            used.extend(*found);
        }
    }
    found
}

/// The folders here, and those of the archive that are missing. One that is here keeps its colour.
fn merged_folders(
    theirs: &[FolderMeta],
    ours: &[ConnectionProfile],
    folders: &[FolderMeta],
) -> Vec<FolderMeta> {
    let here = all_paths(ours, folders);
    let missing = theirs.iter().filter(|f| !here.contains(&f.path));
    folders.iter().chain(missing).cloned().collect()
}

/// Compares the connections of an archive with those here. `rules` are those here, by which a tag
/// can matter.
pub fn match_connections(
    theirs: &[ConnectionProfile],
    their_folders: &[FolderMeta],
    ours: &[ConnectionProfile],
    folders: &[FolderMeta],
    rules: &GuardRules,
) -> Vec<Incoming> {
    let after = merged_folders(their_folders, ours, folders);
    let tag = |p: &ConnectionProfile| effective_color(p.color, p.folder.as_deref(), &after);
    let is_production = |p: &ConnectionProfile| tag(p) == EnvTag::Prod;
    // As the archive's own folders say; one here can have another colour.
    let production_there = |p: &ConnectionProfile| {
        effective_color(p.color, p.folder.as_deref(), their_folders) == EnvTag::Prod
    };
    let place = |to: &mut ConnectionProfile, theirs: &ConnectionProfile| {
        to.color = theirs.color;
        to.folder.clone_from(&theirs.folder);
        if production_there(theirs) && !is_production(to) {
            to.color = EnvTag::Prod;
        }
    };

    let twice: Vec<bool> = theirs
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut before = theirs.iter().take(i);
            before.any(|b| same_target(b, p) && same_name(b, p))
        })
        .collect();
    let once: Vec<&ConnectionProfile> = theirs
        .iter()
        .zip(&twice)
        .filter(|(_, twice)| !**twice)
        .map(|(p, _)| p)
        .collect();
    let mut found = matches(&once, ours).into_iter();

    let mut incoming: Vec<(Incoming, Option<&ConnectionProfile>)> = Vec::new();
    for (p, twice) in theirs.iter().zip(twice) {
        let have = if twice {
            None
        } else {
            found.next().flatten().and_then(|i| ours.get(i))
        };
        let mut notes = Vec::new();
        let (result, fate) = match have {
            _ if twice => (p.clone(), Fate::Twice),
            None => {
                let mut new = p.clone();
                new.id = Uuid::new_v4();
                place(&mut new, p);
                (new, Fate::New)
            }
            Some(have) => {
                let mut to = have.clone();
                place(&mut to, p);
                let why = if is_production(have) && !is_production(&to) {
                    Some("so it counts as production.")
                } else if rules.loosens(tag(have), tag(&to)) {
                    Some("because your rules for risky statements ask for more there.")
                } else {
                    None
                };
                if let Some(why) = why {
                    to.color = have.color;
                    to.folder.clone_from(&have.folder);
                    notes.push(format!("Its folder and colour stay, {why}"));
                }
                take_over(&mut to, p);
                notes.extend(what_stays(have, p));
                (to, Fate::Same { ours: have.id })
            }
        };
        let careful = match fate {
            Fate::New => {
                let all = CarefulPart::ALL.into_iter();
                all.filter(|part| part.is_in(&result)).collect()
            }
            _ => Vec::new(),
        };
        let one = Incoming {
            result,
            fate,
            careful,
            notes,
        };
        incoming.push((one, have));
    }
    name_them(&mut incoming, theirs, ours);
    for (one, have) in &mut incoming {
        if let Some(have) = have {
            let changes = changes(have, &one.result);
            if !changes.is_empty() {
                one.fate = Fate::Update {
                    ours: have.id,
                    changes,
                };
            }
        }
    }
    incoming.into_iter().map(|(one, _)| one).collect()
}

/// Gives each the name it has in the archive if that is free, and a new one a number if not.
fn name_them(
    incoming: &mut [(Incoming, Option<&ConnectionProfile>)],
    theirs: &[ConnectionProfile],
    ours: &[ConnectionProfile],
) {
    let mut names: Vec<(Uuid, String)> = ours.iter().map(|o| (o.id, o.name.clone())).collect();
    // A rename can free the name another one waits for. Each gets its name once, so this ends.
    loop {
        let mut renamed = false;
        for ((one, have), p) in incoming.iter_mut().zip(theirs) {
            let Some(have) = have else { continue };
            let wanted = p.name.to_lowercase();
            let taken = names
                .iter()
                .any(|(id, name)| *id != have.id && name.to_lowercase() == wanted);
            if one.result.name == p.name || taken || p.name.trim().is_empty() {
                continue;
            }
            one.result.name.clone_from(&p.name);
            if let Some((_, name)) = names.iter_mut().find(|(id, _)| *id == have.id) {
                name.clone_from(&p.name);
            }
            renamed = true;
        }
        if !renamed {
            break;
        }
    }
    let mut taken: BTreeSet<String> = names.iter().map(|(_, n)| n.to_lowercase()).collect();
    let mut new: Vec<&mut Incoming> = incoming
        .iter_mut()
        .map(|(one, _)| one)
        .filter(|one| one.fate == Fate::New)
        .collect();
    // A name with a number must not be the one another has in the archive: the next import would
    // take one for the other.
    new.retain(|one| !taken.insert(one.result.name.to_lowercase()));
    for one in new {
        let name = free_name(&one.result.name, &taken);
        taken.insert(name.to_lowercase());
        one.notes
            .push(format!("Its name is taken here, so it is called {name}."));
        one.result.name = name;
    }
}

/// What a connection here gets from the same one in an archive, apart from its name and place.
fn take_over(to: &mut ConnectionProfile, theirs: &ConnectionProfile) {
    to.connect_timeout = theirs.connect_timeout;
    let session = &theirs.session;
    to.session.statement_timeout_secs = session.statement_timeout_secs;
    to.session.lock_timeout_secs = session.lock_timeout_secs;
    to.session.idle_in_transaction_timeout_secs = session.idle_in_transaction_timeout_secs;
    to.session.keepalive_secs = session.keepalive_secs;
    to.visibility = theirs.visibility.clone();
}

/// What is different in the archive and stays as it is here.
fn what_stays(have: &ConnectionProfile, theirs: &ConnectionProfile) -> Vec<String> {
    let mut stays = Vec::new();
    let mut note = |differs: bool, what: &str| {
        if differs {
            stays.push(what.to_string());
        }
    };
    note(have.tls != theirs.tls, "TLS stays as it is here.");
    note(
        have.auth != theirs.auth || have.auth_source != theirs.auth_source,
        "How it signs in stays as it is here.",
    );
    note(
        have.read_only != theirs.read_only,
        "Read-only stays as it is here.",
    );
    note(
        have.options != theirs.options,
        "The server options stay as they are here.",
    );
    let (ours, their) = (&have.session, &theirs.session);
    note(
        ours.startup_script != their.startup_script,
        "The startup script stays as it is here.",
    );
    note(
        ours.extra_sets != their.extra_sets,
        "The SET lines stay as they are here.",
    );
    note(
        ours.app_name_suffix != their.app_name_suffix,
        "The application name stays as it is here.",
    );
    note(
        have.sqlite != theirs.sqlite || have.duckdb != theirs.duckdb || have.ddl != theirs.ddl,
        "How it is opened stays as it is here.",
    );
    stays
}

fn changes(from: &ConnectionProfile, to: &ConnectionProfile) -> Vec<FieldChange> {
    let mut all = Vec::new();
    let mut compare = |field: &'static str, from: String, to: String| {
        if from != to {
            all.push(FieldChange { field, from, to });
        }
    };
    let folder = |p: &ConnectionProfile| p.folder.clone().unwrap_or_else(|| "none".into());
    let seconds = |s: Option<u64>| match s {
        None => "not set".to_string(),
        Some(0) => "off".to_string(),
        Some(s) => format!("{s} s"),
    };
    let patterns = |p: &PatternList| {
        let all = if p.include.is_empty() {
            "all".to_string()
        } else {
            p.include.join(", ")
        };
        match p.exclude.is_empty() {
            true => all,
            false => format!("{all} without {}", p.exclude.join(", ")),
        }
    };
    compare("Name", from.name.clone(), to.name.clone());
    compare("Folder", folder(from), folder(to));
    compare("Colour", color(from.color), color(to.color));
    compare(
        "Connect timeout",
        format!("{} s", from.connect_timeout),
        format!("{} s", to.connect_timeout),
    );
    let (a, b) = (&from.session, &to.session);
    for (field, from, to) in [
        (
            "Statement timeout",
            a.statement_timeout_secs,
            b.statement_timeout_secs,
        ),
        ("Lock timeout", a.lock_timeout_secs, b.lock_timeout_secs),
        (
            "Idle transaction timeout",
            a.idle_in_transaction_timeout_secs,
            b.idle_in_transaction_timeout_secs,
        ),
        ("Keep-alive", Some(a.keepalive_secs), Some(b.keepalive_secs)),
    ] {
        compare(field, seconds(from), seconds(to));
    }
    let (a, b) = (&from.visibility, &to.visibility);
    compare(
        "Databases shown",
        patterns(&a.databases),
        patterns(&b.databases),
    );
    compare("Schemas shown", patterns(&a.schemas), patterns(&b.schemas));
    all
}

fn color(tag: EnvTag) -> String {
    match tag {
        EnvTag::None => "none".into(),
        EnvTag::Dev => "development".into(),
        EnvTag::Staging => "staging".into(),
        EnvTag::Prod => "production".into(),
        EnvTag::Custom([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

/// The connections and folders after an import. `ticked` is asked for each careful part of a new
/// connection, by its place in `incoming`; one without its tick is left out.
pub fn merge_connections(
    incoming: &[Incoming],
    ticked: impl Fn(usize, CarefulPart) -> bool,
    their_folders: &[FolderMeta],
    ours: &[ConnectionProfile],
    folders: &[FolderMeta],
) -> (Vec<ConnectionProfile>, Vec<FolderMeta>) {
    let after = merged_folders(their_folders, ours, folders);
    let mut all = ours.to_vec();
    for (i, one) in incoming.iter().enumerate() {
        match &one.fate {
            Fate::New => {
                let mut new = one.result.clone();
                for part in one.careful.iter().filter(|part| !ticked(i, **part)) {
                    part.take_out(&mut new);
                }
                if new.auth == AuthMethod::Cert && new.tls.client_cert.is_none() {
                    new.auth = AuthMethod::Password;
                }
                all.push(new);
            }
            Fate::Update { ours, .. } => {
                if let Some(have) = all.iter_mut().find(|p| p.id == *ours) {
                    *have = one.result.clone();
                }
            }
            Fate::Same { .. } | Fate::Twice => {}
        }
    }
    // A folder that was here only because of a connection which has now left it.
    let after = merged_folders(their_folders, &all, &after);
    (all, after)
}

#[cfg(test)]
#[path = "connections_tests.rs"]
mod tests;
