//! Which of the connections found can be saved, given the ones that are there and what the user
//! chose so far.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::{Found, State};
use crate::workspace::not_shareable;
use crate::{AuthMethod, AuthSource, ConnectionProfile};

/// What the user chose for one [`Found`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub ticked: bool,
    pub user: String,
}

/// Whether one [`Found`] can be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ready,
    /// The tool keeps the user name where SaveSlot does not read it.
    NeedsUser,
    /// The name of a connection with the same target.
    Have(String),
    /// The position of a ticked one before it with the same target.
    SameAs(usize),
    /// What a workspace file may not have.
    NotShareable(Vec<String>),
    Refused,
}

/// Everything that can come along as it was is ticked, with the user name that is known.
pub fn first_choices(found: &[Found]) -> Vec<Choice> {
    found
        .iter()
        .map(|f| Choice {
            ticked: f.state == State::Ready,
            user: f.profile.user.clone(),
        })
        .collect()
}

/// One verdict for each of `found`. `existing` are the connections kept where these would go.
pub fn review(
    found: &[Found],
    choices: &[Choice],
    existing: &[&ConnectionProfile],
    in_workspace: bool,
) -> Vec<Verdict> {
    // The ones that are imported, which a later one may repeat.
    let mut taken: Vec<(usize, ConnectionProfile)> = Vec::new();
    let mut verdicts = Vec::with_capacity(found.len());
    for (i, (f, choice)) in found.iter().zip(choices).enumerate() {
        let p = with_user(f, choice);
        let verdict = verdict(f, &p, existing, &taken, in_workspace);
        if choice.ticked && verdict == Verdict::Ready {
            taken.push((i, p));
        }
        verdicts.push(verdict);
    }
    verdicts
}

fn with_user(found: &Found, choice: &Choice) -> ConnectionProfile {
    let mut p = found.profile.clone();
    if p.is_networked() {
        p.user = choice.user.trim().to_owned();
    }
    p
}

fn verdict(
    found: &Found,
    p: &ConnectionProfile,
    existing: &[&ConnectionProfile],
    taken: &[(usize, ConnectionProfile)],
    in_workspace: bool,
) -> Verdict {
    if matches!(found.state, State::Refused(_)) {
        return Verdict::Refused;
    }
    if in_workspace {
        let refused = not_shareable(p);
        if !refused.is_empty() {
            return Verdict::NotShareable(refused);
        }
    }
    // Two users on one database are two connections, so there is nothing to compare before.
    if p.is_networked() && p.user.is_empty() {
        return Verdict::NeedsUser;
    }
    if let Some(have) = existing.iter().find(|e| e.same_target(p)) {
        return Verdict::Have(have.name.clone());
    }
    if let Some((first, _)) = taken.iter().find(|(_, t)| t.same_target(p)) {
        return Verdict::SameAs(*first);
    }
    Verdict::Ready
}

/// What to save: the ticked ones that are ready, each with an id of its own and a name that is not
/// taken. The password is asked for on the first connect.
pub fn chosen(
    found: &[Found],
    choices: &[Choice],
    existing: &[&ConnectionProfile],
    in_workspace: bool,
) -> Vec<ConnectionProfile> {
    let mut names: BTreeSet<String> = existing.iter().map(|p| p.name.to_lowercase()).collect();
    review(found, choices, existing, in_workspace)
        .into_iter()
        .zip(found.iter().zip(choices))
        .filter(|(verdict, (_, choice))| choice.ticked && *verdict == Verdict::Ready)
        .map(|(_, (f, choice))| {
            let mut p = with_user(f, choice);
            p.id = Uuid::new_v4();
            p.auth = AuthMethod::Password;
            p.auth_source = AuthSource::Keychain;
            p.name = free_name(&p.name, &names);
            names.insert(p.name.to_lowercase());
            p
        })
        .collect()
}

/// `name`, with a number if it is in `taken`, which is in small letters.
pub(crate) fn free_name(name: &str, taken: &BTreeSet<String>) -> String {
    let is_free = |name: &String| !taken.contains(&name.to_lowercase());
    std::iter::once(name.to_owned())
        .chain((2u32..).map(|n| format!("{name} ({n})")))
        .find(is_free)
        .unwrap_or_else(|| name.to_owned())
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
