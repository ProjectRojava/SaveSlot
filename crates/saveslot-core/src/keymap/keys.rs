//! One or two key presses in one spelling. GPUI takes any word as a key, so a typo would silently
//! bind nothing: everything is checked here first.

use std::fmt;

use super::Os;

/// Keys that have a name rather than a character.
const NAMED: &[&str] = &[
    "enter",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];

/// Keys that stay what they are in a text field, with or without Shift.
const FIXED_IN_TEXT: &[&str] = &[
    "enter",
    "escape",
    "tab",
    "backspace",
    "delete",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];

/// The keys of a US keyboard that type a sign with Shift, each followed by that sign.
const SHIFTED: &str = "1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?`~";

/// Shift pressed by itself. Only Shift twice is a shortcut.
const SHIFT: &str = "shift";

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Press {
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    function: bool,
    key: String,
}

/// The keys of a shortcut: one press, or two one after the other.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Keys(Vec<Press>);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeysProblem {
    #[error("no key is given")]
    Empty,
    #[error("there is no modifier `{0}`")]
    UnknownModifier(String),
    #[error("there is no key `{0}`")]
    UnknownKey(String),
    #[error("a shortcut has at most two steps")]
    TooLong,
}

impl Press {
    fn parse(text: &str, os: Os) -> Result<Self, KeysProblem> {
        // A `-` key ends the press: `-`, `ctrl--`.
        let (modifiers, key) = match text.strip_suffix('-') {
            Some("") => ("", "-"),
            Some(rest) if rest.ends_with('-') => (rest.trim_end_matches('-'), "-"),
            _ => text.rsplit_once('-').unwrap_or(("", text)),
        };
        let mut press = Self::default();
        for m in modifiers.split('-').filter(|_| !modifiers.is_empty()) {
            match m {
                "ctrl" => press.ctrl = true,
                "alt" => press.alt = true,
                "shift" => press.shift = true,
                "cmd" | "super" | "win" => press.cmd = true,
                "fn" => press.function = true,
                "secondary" if os == Os::MacOs => press.cmd = true,
                "secondary" => press.ctrl = true,
                _ => return Err(KeysProblem::UnknownModifier(m.to_owned())),
            }
        }
        let is_function = key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n) && key == format!("f{n}"));
        let mut chars = key.chars();
        let character = match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_control() && !c.is_whitespace() => Some(c),
            _ => None,
        };
        if character.is_some_and(|c| c.is_ascii_uppercase()) {
            press.shift = true;
        }
        if character.is_none() && !is_function && !NAMED.contains(&key) {
            return Err(KeysProblem::UnknownKey(key.to_owned()));
        }
        press.key = key.to_ascii_lowercase();
        press.type_the_sign();
        Ok(press)
    }

    /// The systems report the sign that Shift makes, and no Shift: Ctrl+Shift+/ arrives as Ctrl+?.
    /// So that is the one spelling.
    fn type_the_sign(&mut self) {
        let mut chars = self.key.chars();
        let (Some(key), None) = (chars.next(), chars.next()) else {
            return;
        };
        if !self.shift || key.is_alphabetic() {
            return;
        }
        let mut pairs = SHIFTED
            .chars()
            .step_by(2)
            .zip(SHIFTED.chars().skip(1).step_by(2));
        if let Some((_, sign)) = pairs.find(|(plain, _)| *plain == key) {
            self.key = sign.to_string();
        }
        self.shift = false;
    }

    /// No modifier, or only Shift.
    fn is_plain(&self) -> bool {
        !(self.ctrl || self.alt || self.cmd || self.function)
    }

    fn caps(&self) -> Vec<String> {
        let modifiers = [
            (self.ctrl, "Ctrl"),
            (self.cmd, "Cmd"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.function, "Fn"),
        ];
        let mut caps: Vec<String> = modifiers
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| name.to_owned())
            .collect();
        caps.push(match self.key.as_str() {
            "escape" => "Esc".to_owned(),
            "pageup" => "PageUp".to_owned(),
            "pagedown" => "PageDown".to_owned(),
            key => {
                let mut chars = key.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default()
            }
        });
        caps
    }

    fn write(&self, out: &mut String, secondary: Option<Os>) {
        let mac = secondary == Some(Os::MacOs);
        for (on, name) in [
            (self.cmd && mac, "secondary-"),
            (self.ctrl && secondary.is_some() && !mac, "secondary-"),
            (self.ctrl && (secondary.is_none() || mac), "ctrl-"),
            (self.alt, "alt-"),
            (self.shift, "shift-"),
            (self.cmd && !mac, "cmd-"),
            (self.function, "fn-"),
        ] {
            if on {
                out.push_str(name);
            }
        }
        out.push_str(&self.key);
    }
}

impl Keys {
    /// `ctrl-shift-e`, `secondary-k secondary-s`, `shift shift`. `secondary` is Cmd on macOS and
    /// Ctrl elsewhere.
    pub fn parse(text: &str, os: Os) -> Result<Self, KeysProblem> {
        let steps: Vec<&str> = text.split_whitespace().collect();
        if steps == [SHIFT, SHIFT] {
            let shift = Press {
                key: SHIFT.to_owned(),
                ..Press::default()
            };
            return Ok(Self(vec![shift.clone(), shift]));
        }
        match steps.len() {
            0 => Err(KeysProblem::Empty),
            1 | 2 => steps
                .into_iter()
                .map(|s| Press::parse(s, os))
                .collect::<Result<_, _>>()
                .map(Self),
            _ => Err(KeysProblem::TooLong),
        }
    }

    fn text(&self, secondary: Option<Os>) -> String {
        let mut out = String::new();
        for (i, press) in self.0.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            press.write(&mut out, secondary);
        }
        out
    }

    /// As GPUI reads them, with the modifiers of this system.
    pub fn gpui(&self) -> String {
        self.text(None)
    }

    /// As a file on `os` holds them: its main modifier is `secondary`, so that another system
    /// reads its own.
    pub fn for_file(&self, os: Os) -> String {
        self.text(Some(os))
    }

    /// The key caps of each step.
    pub fn caps(&self) -> Vec<Vec<String>> {
        self.0.iter().map(Press::caps).collect()
    }

    /// Whether the first press moves the cursor or edits in every text field.
    pub fn is_fixed_in_text(&self) -> bool {
        self.0
            .first()
            .is_some_and(|p| p.is_plain() && FIXED_IN_TEXT.contains(&p.key.as_str()))
    }

    /// Whether the first press writes a character into a text field.
    pub fn types_text(&self) -> bool {
        self.0
            .first()
            .is_some_and(|p| p.is_plain() && (p.key == "space" || p.key.chars().count() == 1))
    }

    /// Whether the system usually keeps these keys to itself, so that no app sees them.
    pub fn is_taken_by_system(&self, os: Os) -> bool {
        let known: &[&str] = match os {
            Os::MacOs => &["cmd-tab", "cmd-shift-tab", "cmd-space"],
            Os::Windows | Os::Linux => &["alt-tab", "alt-shift-tab", "alt-f4", "ctrl-alt-delete"],
        };
        known
            .iter()
            .any(|k| Self::parse(k, os).is_ok_and(|k| k.0.first() == self.0.first()))
    }

    /// Whether these are the first step of `other`, so that they would have to wait for it.
    pub fn starts(&self, other: &Self) -> bool {
        self.0.len() < other.0.len() && other.0.starts_with(&self.0)
    }
}

/// As people read them: `Ctrl+Shift+E`, `Ctrl+K Ctrl+S`.
impl fmt::Display for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, step) in self.caps().iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            f.write_str(&step.join("+"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
