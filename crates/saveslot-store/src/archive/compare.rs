//! What an archive would change here, and the files after the change. Both come from the same
//! steps, so that what is shown is what is done. Nothing is written.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_core::archive::{
    Archive, CarefulPart, ConfigFile, Fate, FieldChange, Incoming, Section, match_connections,
    merge_connections,
};
use saveslot_core::external_tool::{ExternalTool, ToolsDoc, same_name};
use saveslot_core::keymap::{Entry, Preset, read, write};
use saveslot_core::{ConnectionProfile, EnvTag, GuardRules, TlsMode, with_hidden_shown};
use toml_edit::{DocumentMut, Item as TomlItem, TableLike};

use super::setup::{CONNECTIONS, KEYMAP, PLACES, SETTINGS, Setup, TOOLS, limit};
use crate::{StoreError, UserSettings, connections, settings};

/// Whether a text of this section can be used, from the app: the crates that read styles and
/// themes are above this one.
pub type Judge<'a> = &'a dyn Fn(Section, &str) -> Result<(), String>;

/// What an import would do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    /// Those an archive has something for, in the order of [`Section::ALL`]. Tools are only here
    /// with what was left out: each of them is in [`Self::careful`].
    pub sections: Vec<SectionPreview>,
    /// What starts programs, runs SQL, reads secrets or allows more than now.
    pub careful: Vec<Careful>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SectionPreview {
    pub section: Section,
    pub items: Vec<Item>,
    /// How many are here already.
    pub same: usize,
    /// A name, and why it is not imported.
    pub left_out: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub change: Change,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    New(String),
    Value {
        from: String,
        to: String,
    },
    Fields(Vec<FieldChange>),
    /// A whole file.
    Text {
        from: String,
        to: String,
    },
}

impl Change {
    fn is_new(&self) -> bool {
        matches!(self, Self::New(_))
    }
}

/// Something to be ticked by itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CarefulId {
    Tool(String),
    /// By its place in the archive.
    Connection(usize, CarefulPart),
    /// Rules that allow more than now.
    Guard,
    /// Where the map comes from.
    Map,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Careful {
    pub id: CarefulId,
    /// The name of the tool or connection.
    pub title: String,
    /// What the user decides about, whole.
    pub text: String,
}

/// What the user ticked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ticks {
    pub sections: BTreeSet<Section>,
    pub careful: BTreeSet<CarefulId>,
}

/// The files after an import, and what it did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Merged {
    /// By path in the config folder, with `/`; only those that change.
    pub files: BTreeMap<String, String>,
    pub report: Report,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// How many are new and how many changed, by section.
    pub sections: Vec<(Section, usize, usize)>,
    /// A name, and why it was not imported.
    pub left_out: Vec<(String, String)>,
}

pub fn compare(archive: &Archive, setup: &Setup, judge: Judge) -> Preview {
    // With nothing ticked there is no text to write, which is all that can fail.
    run(archive, setup, judge, &Ticks::default())
        .map(|(preview, _)| preview)
        .unwrap_or_default()
}

pub fn merged(
    archive: &Archive,
    setup: &Setup,
    judge: Judge,
    ticks: &Ticks,
) -> Result<Merged, StoreError> {
    let (preview, files) = run(archive, setup, judge, ticks)?;
    let mut report = Report::default();
    for s in &preview.sections {
        let (mut new, mut changed) = (0, 0);
        if ticks.sections.contains(&s.section) {
            new = s.items.iter().filter(|i| i.change.is_new()).count();
            changed = s.items.len() - new;
        }
        if ticks.sections.contains(&s.section) || s.section == Section::Tools {
            report.left_out.extend(s.left_out.iter().cloned());
        }
        if s.section == Section::Settings {
            // The weaker rules and the map are settings too.
            for id in [CarefulId::Guard, CarefulId::Map] {
                let there = preview.careful.iter().any(|c| c.id == id);
                changed += usize::from(there && ticks.careful.contains(&id));
            }
        }
        if s.section == Section::Tools {
            for c in &preview.careful {
                if let CarefulId::Tool(name) = &c.id
                    && ticks.careful.contains(&c.id)
                {
                    match setup.tools.iter().any(|t| same_name(&t.name, name)) {
                        true => changed += 1,
                        false => new += 1,
                    }
                }
            }
        }
        if new + changed > 0 {
            report.sections.push((s.section, new, changed));
        }
    }
    for c in &preview.careful {
        let asked = match c.id {
            CarefulId::Connection(..) => ticks.sections.contains(&Section::DataSources),
            _ => true,
        };
        if asked && !ticks.careful.contains(&c.id) {
            let what = match c.id {
                CarefulId::Tool(_) => "this tool was not ticked",
                CarefulId::Guard => "the rules that allow more were not ticked",
                CarefulId::Map => "the map server was not ticked",
                CarefulId::Connection(_, part) => match part {
                    CarefulPart::StartupScript => "its startup script was not ticked",
                    CarefulPart::SessionSets => "its SET lines were not ticked",
                    CarefulPart::PasswordSource => {
                        "where its password comes from was not ticked, so SaveSlot asks for it"
                    }
                    CarefulPart::ClientCertificate => "its client certificate was not ticked",
                    CarefulPart::Options => "its server options were not ticked",
                },
            };
            report.left_out.push((c.title.clone(), what.into()));
        }
    }
    Ok(Merged { files, report })
}

/// The comparison while it is made.
struct Run<'a> {
    archive: &'a Archive,
    setup: &'a Setup,
    judge: Judge<'a>,
    ticks: &'a Ticks,
    preview: Preview,
    files: BTreeMap<String, String>,
}

type Outcome = (Preview, BTreeMap<String, String>);

fn run(
    archive: &Archive,
    setup: &Setup,
    judge: Judge,
    ticks: &Ticks,
) -> Result<Outcome, StoreError> {
    let mut run = Run {
        archive,
        setup,
        judge,
        ticks,
        preview: Preview::default(),
        files: BTreeMap::new(),
    };
    for section in Section::ALL {
        if archive.count(section) == 0
            && !(section == Section::DataSources && !archive.folders.is_empty())
        {
            continue;
        }
        let mut part = SectionPreview {
            section,
            items: Vec::new(),
            same: 0,
            left_out: Vec::new(),
        };
        match section {
            Section::Settings => run.settings(&mut part)?,
            Section::Keymap => run.keymap(&mut part)?,
            Section::CodeStyle | Section::Inspections => run.by_key(&mut part)?,
            Section::Templates | Section::Extractors | Section::Themes => run.whole(&mut part),
            Section::Tools => run.tools(&mut part)?,
            Section::DataSources => run.data_sources(&mut part)?,
        }
        run.preview.sections.push(part);
    }
    show_hidden(&mut run.preview);
    Ok((run.preview, run.files))
}

/// Names and values come from a file somebody else may have made.
fn show_hidden(preview: &mut Preview) {
    let show = |text: &mut String| *text = with_hidden_shown(text);
    preview.careful.iter_mut().for_each(|c| show(&mut c.title));
    for part in &mut preview.sections {
        for item in &mut part.items {
            show(&mut item.title);
            item.note.iter_mut().for_each(show);
            match &mut item.change {
                Change::New(text) => show(text),
                Change::Value { from, to } => [from, to].into_iter().for_each(show),
                Change::Fields(fields) => fields
                    .iter_mut()
                    .flat_map(|f| [&mut f.from, &mut f.to])
                    .for_each(show),
                // Shown side by side, line by line.
                Change::Text { .. } => {}
            }
        }
        for (name, why) in &mut part.left_out {
            show(name);
            show(why);
        }
    }
}

fn shown(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Whether the history of this computer would lose what it keeps now. 0 days keep it for ever.
fn keeps_less(key: &str, now: Option<&toml::Value>, then: &toml::Value) -> bool {
    let (Some(now), Some(then)) = (now.and_then(toml::Value::as_integer), then.as_integer()) else {
        return false;
    };
    match key {
        "history.max_entries" | "history.snapshot_max_mb" => then < now,
        "history.max_age_days" | "history.snapshot_days" => then != 0 && (now == 0 || then < now),
        _ => false,
    }
}

const MAP: [&str; 3] = ["map.tiles", "map.tile_url", "map.tile_attribution"];

impl Run<'_> {
    fn is_ticked(&self, section: Section) -> bool {
        self.ticks.sections.contains(&section)
    }

    /// Whether the file at `path` can be written; if not, that is said.
    fn can_write(&self, path: &str, part: &mut SectionPreview) -> bool {
        match self.setup.blocked(path) {
            Some(why) => {
                part.left_out.push((path.to_string(), why.to_string()));
                false
            }
            None => true,
        }
    }

    fn write(&mut self, path: &str, text: String) {
        if self.setup.text(path) != Some(text.as_str()) {
            self.files.insert(path.to_string(), text);
        }
    }

    fn settings(&mut self, part: &mut SectionPreview) -> Result<(), StoreError> {
        if !self.can_write(SETTINGS, part) {
            return Ok(());
        }
        let ours = settings::flat_with_colors(&self.setup.settings);
        let known = settings::flat_with_colors(&UserSettings::default());
        let theirs = &self.archive.settings;
        // Where the user looks at a map goes to its server.
        let map_now = &self.setup.settings.map;
        let other_server = theirs
            .get("map.tile_url")
            .and_then(toml::Value::as_str)
            .is_some_and(|url| url != map_now.tile_url);
        let turned_on = theirs.get("map.tiles").and_then(toml::Value::as_bool) == Some(true);
        let new_map = other_server || (turned_on && !map_now.tiles);
        let mut chosen: Vec<(&str, toml::Value)> = Vec::new();
        let (mut looser, mut map) = (Vec::new(), Vec::new());
        for (key, value) in theirs {
            let mut leave = |why: &str| part.left_out.push((key.clone(), why.to_string()));
            if PLACES.contains(&key.as_str()) {
                leave("it is a folder on the other computer");
                continue;
            }
            let Some(after) = settings::with(&self.setup.settings, key, value) else {
                leave("SaveSlot cannot use its value");
                continue;
            };
            match settings::flat_with_colors(&after).get(key) {
                Some(kept) if kept == value => {}
                Some(_) => {
                    leave("SaveSlot does not allow its value");
                    continue;
                }
                None => {
                    leave("SaveSlot does not know this setting or its value");
                    continue;
                }
            }
            let now = ours.get(key);
            if now == Some(value) {
                part.same += 1;
                continue;
            }
            if keeps_less(key, now, value) {
                leave("it would delete older history on this computer");
                continue;
            }
            let from = now.map(shown);
            if new_map && MAP.contains(&key.as_str()) {
                let to = match value.as_str() {
                    Some("") => "(SaveSlot's own choice)".into(),
                    _ => shown(value),
                };
                map.push(with_hidden_shown(&format!("{key} = {to}")));
                continue;
            }
            let guard = |s: &UserSettings| GuardRules::from_settings(&s.guard);
            if guard(&after).allows_more_than(&guard(&self.setup.settings)) {
                let rule = key.strip_prefix("guard.").unwrap_or(key);
                looser.push((format!("{rule} = {}", shown(value)), key, value));
                continue;
            }
            let to = shown(value);
            part.items.push(Item {
                title: key.clone(),
                change: match from {
                    Some(from) if known.contains_key(key) || !from.is_empty() => {
                        Change::Value { from, to }
                    }
                    _ => Change::New(to),
                },
                note: None,
            });
            if self.is_ticked(Section::Settings) {
                chosen.push((key, value.clone()));
            }
        }
        if !looser.is_empty() {
            let text: Vec<&str> = looser.iter().map(|(line, ..)| line.as_str()).collect();
            self.preview.careful.push(Careful {
                id: CarefulId::Guard,
                title: "Rules for risky statements".into(),
                text: text.join("\n"),
            });
            if self.ticks.careful.contains(&CarefulId::Guard) {
                chosen.extend(looser.iter().map(|(_, k, v)| (k.as_str(), (*v).clone())));
            }
        }
        if !map.is_empty() {
            self.preview.careful.push(Careful {
                id: CarefulId::Map,
                title: "Map server".into(),
                text: map.join("\n"),
            });
            if self.ticks.careful.contains(&CarefulId::Map) {
                // What the archive does not say is as SaveSlot has it: the name of another
                // server's owner must not stay beside this address.
                for key in MAP {
                    let value = theirs.get(key).or_else(|| known.get(key));
                    chosen.extend(value.map(|v| (key, v.clone())));
                }
            }
        }
        if chosen.is_empty() {
            return Ok(());
        }
        let mut after = self.setup.settings.clone();
        for (key, value) in chosen {
            if let Some(next) = settings::with(&after, key, &value) {
                after = next;
            }
        }
        let text = settings::text(self.setup.text(SETTINGS).unwrap_or_default(), &after)?;
        self.write(SETTINGS, text);
        Ok(())
    }

    fn keymap(&mut self, part: &mut SectionPreview) -> Result<(), StoreError> {
        let Some((_, text)) = self.of(Section::Keymap).next() else {
            return Ok(());
        };
        let text = text.clone();
        if !self.can_write(KEYMAP, part) {
            return Ok(());
        }
        let (os, catalogue) = (self.setup.os, self.setup.catalogue);
        let (theirs, doc) = match (read(&text, os, catalogue), text.parse::<DocumentMut>()) {
            (Ok(theirs), Ok(doc)) => (theirs, doc),
            (Err(e), _) | (_, Err(e)) => {
                let why = format!("it cannot be read: {}", e.message());
                part.left_out.push((KEYMAP.into(), why));
                return Ok(());
            }
        };
        let version = doc.get("version").and_then(TomlItem::as_integer);
        if version.is_some_and(|v| v > i64::from(crate::keymap::FORMAT.version)) {
            let why = "a newer SaveSlot saved it".to_string();
            part.left_out.push((KEYMAP.into(), why));
            return Ok(());
        }
        for skipped in &theirs.skipped {
            let left = (skipped.place.clone(), skipped.why.clone());
            part.left_out.push(left);
        }
        for other in saveslot_core::keymap::Os::ALL {
            if other != os && doc.contains_key(other.name()) {
                let left = (format!("[{}]", other.name()), "it is for another system");
                part.left_out.push((left.0, left.1.to_string()));
            }
        }
        let mut merged = self.setup.keymap.clone();
        let preset = doc.get("preset").and_then(TomlItem::as_str);
        if let Some(preset) = preset.and_then(Preset::from_name) {
            if preset == merged.preset {
                part.same += 1;
            } else {
                part.items.push(Item {
                    title: "preset".into(),
                    change: Change::Value {
                        from: merged.preset.name().into(),
                        to: preset.name().into(),
                    },
                    note: None,
                });
                merged.preset = preset;
            }
        }
        let keys = |e: &Entry| {
            let all: Vec<String> = e.keys.iter().map(ToString::to_string).collect();
            if all.is_empty() {
                "–".to_string()
            } else {
                all.join(", ")
            }
        };
        for entry in theirs.entries {
            let ours = merged
                .entries
                .iter_mut()
                .find(|e| (e.command, e.area) == (entry.command, entry.area));
            let change = match &ours {
                Some(ours) if ours.keys == entry.keys => {
                    part.same += 1;
                    continue;
                }
                Some(ours) => Change::Value {
                    from: keys(ours),
                    to: keys(&entry),
                },
                None => Change::New(keys(&entry)),
            };
            let place = catalogue
                .find(entry.command)
                .and_then(|c| c.places.iter().find(|(area, _)| *area == entry.area));
            part.items.push(Item {
                title: place.map_or(entry.command, |(_, what)| what).to_string(),
                change,
                note: None,
            });
            match ours {
                Some(ours) => *ours = entry,
                None => merged.entries.push(entry),
            }
        }
        if self.is_ticked(Section::Keymap) && !part.items.is_empty() {
            let existing = self.setup.text(KEYMAP).unwrap_or_default();
            let text = write(existing, &merged, os, catalogue)
                .map_err(|e| StoreError::Invalid(format!("{KEYMAP}: {}", e.message())))?;
            self.write(KEYMAP, text);
        }
        Ok(())
    }

    /// The archive's files of `section`.
    fn of(&self, section: Section) -> impl Iterator<Item = (&ConfigFile, &String)> {
        let files = self.archive.files.iter();
        files.filter(move |(f, _)| f.section() == section)
    }

    /// A text that is larger than its reader takes, or that it cannot use.
    fn refusal(&self, section: Section, text: &str) -> Option<String> {
        let (max, why) = limit(section);
        if text.len() as u64 > max {
            return Some(why.to_string());
        }
        (self.judge)(section, text).err()
    }

    /// Code style and inspections: what the archive has goes over what is here, key by key.
    fn by_key(&mut self, part: &mut SectionPreview) -> Result<(), StoreError> {
        let Some((file, text)) = self.of(part.section).next() else {
            return Ok(());
        };
        let (path, text) = (file.path().to_string(), text.clone());
        if !self.can_write(&path, part) {
            return Ok(());
        }
        let mut leave = |why: String| part.left_out.push((path.clone(), why));
        if let Some(why) = self.refusal(part.section, &text) {
            leave(why);
            return Ok(());
        }
        let existing = self.setup.text(&path).unwrap_or_default();
        let parse = |text: &str| -> Result<DocumentMut, StoreError> {
            let read = text.parse::<DocumentMut>();
            read.map_err(|e| StoreError::Invalid(format!("{path}: {}", e.message())))
        };
        let theirs = parse(&text)?;
        let mut doc = parse(existing)?;
        let mut items = Vec::new();
        let mut same = 0;
        lay_over(
            doc.as_table_mut(),
            theirs.as_table(),
            "",
            &mut items,
            &mut same,
        );
        let merged = if existing.trim().is_empty() {
            text
        } else {
            doc.to_string()
        };
        if !items.is_empty()
            && let Some(why) = self.refusal(part.section, &merged)
        {
            leave(why);
            return Ok(());
        }
        part.items = items;
        part.same = same;
        if self.is_ticked(part.section) && !part.items.is_empty() {
            self.write(&path, merged);
        }
        Ok(())
    }

    /// Templates, extractors and themes: a file is taken as it is.
    fn whole(&mut self, part: &mut SectionPreview) {
        let theirs: Vec<(ConfigFile, String)> = self
            .of(part.section)
            .map(|(f, text)| (f.clone(), text.clone()))
            .collect();
        for (file, text) in theirs {
            let have = self.setup.named.keys().find(|f| f.is_same(&file));
            let path = have.map_or(file.path(), |f| f.path()).to_string();
            let ours = have.and_then(|f| self.setup.text(f.path()));
            if ours == Some(text.as_str()) {
                part.same += 1;
                continue;
            }
            // Its own, one some systems take for it, or the folder.
            let blocked = self.setup.files.iter().find_map(|(name, on_disk)| {
                let there = name.to_lowercase();
                let wanted = path.to_lowercase();
                (there == wanted || wanted.starts_with(&format!("{there}/")))
                    .then_some(on_disk.blocked.as_ref())?
            });
            if let Some(why) = blocked {
                part.left_out.push((path, why.clone()));
                continue;
            }
            if let Some(why) = self.refusal(part.section, &text) {
                part.left_out.push((path, why));
                continue;
            }
            part.items.push(Item {
                title: path.clone(),
                change: match ours {
                    Some(from) => Change::Text {
                        from: from.to_string(),
                        to: text.clone(),
                    },
                    None => Change::New(String::new()),
                },
                note: None,
            });
            if self.is_ticked(part.section) {
                self.write(&path, text);
            }
        }
    }

    fn tools(&mut self, part: &mut SectionPreview) -> Result<(), StoreError> {
        if !self.can_write(TOOLS, part) {
            return Ok(());
        }
        let existing = self.setup.text(TOOLS);
        let mut doc = match existing {
            Some(text) => ToolsDoc::parse(text)
                .map_err(|e| StoreError::Invalid(format!("{TOOLS} cannot be read: {e}")))?,
            None => ToolsDoc::new(),
        };
        let mut changed = false;
        for tool in &self.archive.tools {
            let ours = self
                .setup
                .tools
                .iter()
                .find(|t| same_name(&t.name, &tool.name));
            if ours == Some(tool) {
                part.same += 1;
                continue;
            }
            let id = CarefulId::Tool(tool.name.clone());
            let mut text = described(tool);
            if let Some(ours) = ours {
                text = format!("{text}\nNow: {}", described(ours));
            }
            if self.ticks.careful.contains(&id) {
                doc.set(None, tool);
                changed = true;
            }
            self.preview.careful.push(Careful {
                id,
                title: tool.name.clone(),
                text,
            });
        }
        if changed {
            self.write(TOOLS, doc.to_text());
        }
        Ok(())
    }

    fn data_sources(&mut self, part: &mut SectionPreview) -> Result<(), StoreError> {
        if !self.can_write(CONNECTIONS, part) {
            return Ok(());
        }
        let theirs = &self.archive.connections;
        let mut usable: Vec<usize> = Vec::new();
        for (i, p) in theirs.iter().enumerate() {
            match p.validate_form() {
                Ok(()) => usable.push(i),
                Err(e) => part.left_out.push((p.name.clone(), e.to_string())),
            }
        }
        let valid: Vec<ConnectionProfile> = usable
            .iter()
            .filter_map(|i| theirs.get(*i))
            .cloned()
            .collect();
        let (ours, folders) = (&self.setup.connections, &self.setup.folders);
        let their_folders = &self.archive.folders;
        let rules = GuardRules::from_settings(&self.setup.settings.guard);
        let incoming = match_connections(&valid, their_folders, ours, folders, &rules);
        for (one, i) in incoming.iter().zip(&usable) {
            self.connection(one, *i, part);
        }
        let place = |at: usize| usable.get(at).copied().unwrap_or_default();
        let is_ticked = |at, p| {
            self.ticks
                .careful
                .contains(&CarefulId::Connection(place(at), p))
        };
        let (connections, after) =
            merge_connections(&incoming, is_ticked, their_folders, ours, folders);
        for new in after.iter().filter(|f| !folders.contains(f)) {
            part.items.push(Item {
                title: new.path.clone(),
                change: Change::New("folder".into()),
                note: None,
            });
        }
        let changed = connections != *ours || after != *folders;
        if self.is_ticked(Section::DataSources) && changed {
            self.write(CONNECTIONS, connections::text(&connections, &after)?);
        }
        Ok(())
    }

    fn connection(&mut self, one: &Incoming, at: usize, part: &mut SectionPreview) {
        let p = &one.result;
        let mut notes = one.notes.clone();
        let change = match &one.fate {
            Fate::New => {
                let missing = p.missing_files();
                notes.extend(
                    missing
                        .iter()
                        .map(|path| format!("{} is not on this computer.", path.display())),
                );
                if p.is_networked() && p.tls.mode == TlsMode::Disable {
                    notes.push("Without TLS.".into());
                }
                let mut address = p.summary();
                match p.color {
                    EnvTag::Prod => address.push_str(" · production"),
                    EnvTag::Staging => address.push_str(" · staging"),
                    _ => {}
                }
                if let Some(proxy) = p.transport.address() {
                    let kind = p.transport.label();
                    address.push_str(&format!(" · through the {kind} {proxy}"));
                }
                Change::New(address)
            }
            Fate::Update { changes, .. } => Change::Fields(changes.clone()),
            Fate::Same { .. } => {
                part.same += 1;
                let left = notes.iter().map(|note| (p.name.clone(), as_reason(note)));
                part.left_out.extend(left);
                return;
            }
            Fate::Twice => {
                let why = "it is in the file twice".to_string();
                part.left_out.push((p.name.clone(), why));
                return;
            }
        };
        part.items.push(Item {
            title: p.name.clone(),
            change,
            note: (!notes.is_empty()).then(|| notes.join(" ")),
        });
        for careful in &one.careful {
            self.preview.careful.push(Careful {
                id: CarefulId::Connection(at, *careful),
                title: p.name.clone(),
                text: careful.shown(p),
            });
        }
    }
}

/// A tool on one line, whole.
fn described(tool: &ExternalTool) -> String {
    let mut line = tool.command_line();
    if !tool.folder.is_empty() {
        line.push_str(&format!(" (in {})", with_hidden_shown(&tool.folder)));
    }
    if tool.output == saveslot_core::external_tool::ToolOutput::Console {
        line.push_str(" (output to a new console)");
    }
    line
}

/// Writes the keys of `theirs` over those of `ours`, and names each that is new or different.
/// Comments here stay.
fn lay_over(
    ours: &mut dyn TableLike,
    theirs: &dyn TableLike,
    prefix: &str,
    items: &mut Vec<Item>,
    same: &mut usize,
) {
    for (key, item) in theirs.iter() {
        let title = format!("{prefix}{key}");
        if let Some(inner) = item.as_table_like() {
            if !ours.get(key).is_some_and(TomlItem::is_table_like) {
                let mut table = toml_edit::Table::new();
                table.set_implicit(inner.is_empty());
                ours.insert(key, TomlItem::Table(table));
            }
            if let Some(ours) = ours.get_mut(key).and_then(TomlItem::as_table_like_mut) {
                lay_over(ours, inner, &format!("{title}."), items, same);
            }
            continue;
        }
        let Some(value) = item.as_value() else {
            continue;
        };
        let plain = |v: &toml_edit::Value| {
            let mut v = v.clone();
            v.decor_mut().clear();
            v.to_string()
        };
        let old = ours.get(key).and_then(TomlItem::as_value);
        let text = |v: &toml_edit::Value| v.as_str().map_or_else(|| plain(v), str::to_string);
        let change = match old {
            Some(old) if text(old) == text(value) => {
                *same += 1;
                continue;
            }
            Some(old) => Change::Value {
                from: text(old),
                to: text(value),
            },
            None => Change::New(text(value)),
        };
        let mut new = value.clone();
        match old {
            Some(old) => *new.decor_mut() = old.decor().clone(),
            None => new.decor_mut().clear(),
        }
        match ours.get_mut(key) {
            Some(there) => *there = TomlItem::Value(new),
            None => {
                ours.insert(key, TomlItem::Value(new));
            }
        }
        items.push(Item {
            title,
            change,
            note: None,
        });
    }
}

/// A note, as the end of "Shop: left out, …". "TLS" keeps its capitals.
fn as_reason(note: &str) -> String {
    let note = note.trim_end_matches('.');
    let mut chars = note.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second)) if !second.is_uppercase() => {
            first.to_lowercase().chain(note.chars().skip(1)).collect()
        }
        _ => note.to_string(),
    }
}
