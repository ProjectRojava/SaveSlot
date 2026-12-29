//! The one table of shortcuts: the user's entries over the chosen preset over the SaveSlot preset.
//! In one area a key belongs to one command; what loses a key says to whom.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use super::{Area, Catalogue, Command, Entry, Keys, Os, Skipped};

/// Where the shortcuts of a row come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    SaveSlot,
    Preset,
    User,
}

/// A command in one area with the shortcuts that work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub command: &'static Command,
    pub area: Area,
    pub keys: Vec<Keys>,
    pub source: Source,
    /// Keys it would have, and the command that has them.
    pub lost: Vec<(Keys, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// Two entries of one file claim the same key in the same area.
    Same {
        keys: Keys,
        area: Area,
        winner: &'static str,
        loser: &'static str,
    },
    /// `short` has to wait to see whether it becomes `long`.
    Waits { short: Keys, long: Keys },
}

/// Every command that can have a shortcut, in each of its areas, in the catalogue's order.
#[derive(Debug, Clone)]
pub struct Table {
    catalogue: &'static Catalogue,
    rows: Vec<Row>,
    conflicts: Vec<Conflict>,
    /// The keys of each row without the user's entries.
    shipped: Vec<Vec<Keys>>,
}

impl Table {
    pub fn build(
        catalogue: &'static Catalogue,
        base: &[Entry],
        preset: &[Entry],
        user: &[Entry],
    ) -> Self {
        let (shipped, _) = assign(
            catalogue,
            &[(Source::Preset, preset), (Source::SaveSlot, base)],
        );
        let (rows, mut conflicts) = assign(
            catalogue,
            &[
                (Source::User, user),
                (Source::Preset, preset),
                (Source::SaveSlot, base),
            ],
        );
        for (i, a) in rows.iter().enumerate() {
            for (j, b) in rows.iter().enumerate() {
                let meet = a.area == b.area
                    || a.area.outer().contains(&b.area)
                    || b.area.outer().contains(&a.area);
                if i == j && a.keys.len() < 2 || !meet {
                    continue;
                }
                for short in &a.keys {
                    for long in b.keys.iter().filter(|long| short.starts(long)) {
                        let waits = Conflict::Waits {
                            short: short.clone(),
                            long: long.clone(),
                        };
                        if !conflicts.contains(&waits) {
                            conflicts.push(waits);
                        }
                    }
                }
            }
        }
        Self {
            catalogue,
            rows,
            conflicts,
            shipped: shipped.into_iter().map(|r| r.keys).collect(),
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn row(&self, command: &str, area: Area) -> Option<&Row> {
        self.position(command, area).and_then(|i| self.rows.get(i))
    }

    fn position(&self, command: &str, area: Area) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.command.name == command && r.area == area)
    }

    /// The shortcuts a command has in an area when the user changed nothing.
    pub fn shipped(&self, command: &str, area: Area) -> &[Keys] {
        self.position(command, area)
            .and_then(|i| self.shipped.get(i))
            .map_or(&[], Vec::as_slice)
    }

    /// What the keys run, the innermost area first.
    pub fn runs(&self, keys: &Keys) -> Vec<&Row> {
        let mut found: Vec<&Row> = self.rows.iter().filter(|r| r.keys.contains(keys)).collect();
        found.sort_by_key(|r| Reverse(r.area.outer().len()));
        found
    }

    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// The commands of inner areas that take keys of this one, without the pairs that are meant so.
    pub fn hidden_by(&self, command: &str, area: Area) -> Vec<(Keys, &Row)> {
        let Some(row) = self.row(command, area) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for keys in &row.keys {
            for inner in &self.rows {
                if inner.area.outer().contains(&area)
                    && inner.keys.contains(keys)
                    && self.is_surprise(row, inner)
                {
                    found.push((keys.clone(), inner));
                }
            }
        }
        found
    }

    /// The commands of outer areas whose keys this one takes, without the pairs that are meant so.
    pub fn hides(&self, command: &str, area: Area) -> Vec<(Keys, &Row)> {
        let Some(row) = self.row(command, area) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for keys in &row.keys {
            for outer in &self.rows {
                if area.outer().contains(&outer.area)
                    && outer.keys.contains(keys)
                    && self.is_surprise(outer, row)
                {
                    found.push((keys.clone(), outer));
                }
            }
        }
        found
    }

    /// Whether nobody expects the inner command to take a key of the outer one.
    fn is_surprise(&self, outer: &Row, inner: &Row) -> bool {
        let pair = (outer.command.name, inner.command.name);
        pair.0 != pair.1 && !self.catalogue.meant.contains(&pair)
    }
}

/// Gives each key of an area to the first layer that wants it.
fn assign(
    catalogue: &'static Catalogue,
    layers: &[(Source, &[Entry])],
) -> (Vec<Row>, Vec<Conflict>) {
    let mut rows: Vec<Row> = catalogue
        .commands
        .iter()
        .filter(|c| c.assignable)
        .flat_map(|command| {
            command.places.iter().map(move |(area, _)| Row {
                command,
                area: *area,
                keys: Vec::new(),
                source: Source::SaveSlot,
                lost: Vec::new(),
            })
        })
        .collect();
    let place: HashMap<(&str, Area), usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| ((r.command.name, r.area), i))
        .collect();
    let mut set: Vec<bool> = vec![false; rows.len()];
    let mut taken: HashMap<(Area, &Keys), (&'static str, Source)> = HashMap::new();
    let mut conflicts = Vec::new();
    for (source, entries) in layers {
        let mut entries: Vec<(usize, &Entry)> = entries
            .iter()
            .filter_map(|e| place.get(&(e.command, e.area)).map(|i| (*i, e)))
            .collect();
        // In the user's file the first one wins; a preset has no order to speak of.
        if *source != Source::User {
            entries.sort_by_key(|(i, _)| *i);
        }
        for (i, entry) in entries {
            let (Some(row), Some(set)) = (rows.get_mut(i), set.get_mut(i)) else {
                continue;
            };
            if std::mem::replace(set, true) {
                continue;
            }
            row.source = *source;
            for keys in &entry.keys {
                match taken.get(&(entry.area, keys)) {
                    None => {
                        taken.insert((entry.area, keys), (entry.command, *source));
                        row.keys.push(keys.clone());
                    }
                    Some((winner, _)) if *winner == entry.command => {}
                    Some((winner, by)) => {
                        row.lost.push((keys.clone(), winner));
                        if by == source {
                            conflicts.push(Conflict::Same {
                                keys: keys.clone(),
                                area: entry.area,
                                winner,
                                loser: entry.command,
                            });
                        }
                    }
                }
            }
        }
    }
    (rows, conflicts)
}

/// Gives a command these shortcuts in an area. An entry that says what the preset does anyway is
/// removed, so the file holds only what differs.
pub fn set(entries: &mut Vec<Entry>, table: &Table, command: &str, area: Area, keys: Vec<Keys>) {
    let Some(row) = table.row(command, area) else {
        return;
    };
    let old = entries
        .iter()
        .position(|e| e.command == command && e.area == area);
    if keys == table.shipped(command, area) {
        if let Some(i) = old {
            entries.remove(i);
        }
        return;
    }
    let entry = Entry {
        command: row.command.name,
        area,
        keys,
    };
    match old.and_then(|i| entries.get_mut(i)) {
        Some(e) => *e = entry,
        None => entries.push(entry),
    }
}

/// Moves a key from one command to another.
pub fn take(
    entries: &mut Vec<Entry>,
    table: &Table,
    keys: &Keys,
    from: (&str, Area),
    to: (&str, Area),
) {
    let (Some(giver), Some(taker)) = (table.row(from.0, from.1), table.row(to.0, to.1)) else {
        return;
    };
    // In the same area a shipped shortcut gives way by itself, and comes back when the other
    // command is reset.
    if from.1 != to.1 || giver.source == Source::User {
        let left = giver.keys.iter().filter(|k| *k != keys).cloned().collect();
        set(entries, table, from.0, from.1, left);
    }
    let mut all = taker.keys.clone();
    if !all.contains(keys) {
        all.push(keys.clone());
    }
    set(entries, table, to.0, to.1, all);
}

/// `[keybindings]` of SaveSlot 0.9 and older (keys to command) as entries: each command keeps the
/// keys it has in `table` and gets the old ones, in its own areas.
pub fn from_overrides(
    old: &BTreeMap<String, String>,
    table: &Table,
    os: Os,
) -> (Vec<Entry>, Vec<Skipped>) {
    let mut entries: Vec<Entry> = Vec::new();
    let mut skipped = Vec::new();
    for (text, name) in old {
        if let Err(why) = add_override(&mut entries, text, name, table, os) {
            skipped.push(Skipped {
                place: format!("{text} = \"{name}\""),
                why,
            });
        }
    }
    (entries, skipped)
}

fn add_override(
    entries: &mut Vec<Entry>,
    text: &str,
    name: &str,
    table: &Table,
    os: Os,
) -> Result<(), String> {
    let command = table
        .catalogue
        .find(name)
        .ok_or("there is no such command")?;
    if !command.assignable {
        return Err("this command cannot have a shortcut".into());
    }
    let keys = Keys::parse(text, os).map_err(|e| e.to_string())?;
    let mut refused = None;
    let mut added = false;
    for (area, _) in command.places {
        if let Some(why) = area.refusal(&keys) {
            refused.get_or_insert(why);
            continue;
        }
        added = true;
        let at = entries
            .iter_mut()
            .find(|e| e.command == command.name && e.area == *area);
        if let Some(entry) = at {
            if !entry.keys.contains(&keys) {
                entry.keys.push(keys.clone());
            }
            continue;
        }
        let mut all = table
            .row(command.name, *area)
            .map_or_else(Vec::new, |r| r.keys.clone());
        if !all.contains(&keys) {
            all.push(keys.clone());
        }
        entries.push(Entry {
            command: command.name,
            area: *area,
            keys: all,
        });
    }
    match refused {
        Some(why) if !added => Err(why),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
