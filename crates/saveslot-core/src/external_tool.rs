//! External tools (ADR-104): a program of the user's own, run on the file, the selection or the
//! data source in front. Its arguments are a list and never pass through a shell, and nothing
//! gives it the password. No I/O here.

mod file;

use std::fmt;

pub use file::{TOOLS_NEEDS, TOOLS_VERSION, ToolsDoc};

use crate::careful::{is_hidden, with_hidden_shown};
use crate::workspace::{holds_secret, is_secret_name};

/// How much of the selection the log shows.
const SHOWN_SELECTION: usize = 200;

/// Where a tool's standard output goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolOutput {
    /// The log in Background Tasks.
    #[default]
    Tasks,
    /// A new console, once the program ended well.
    Console,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalTool {
    /// What tells it from the others, without regard to capitals.
    pub name: String,
    /// A full path, or a name to look for.
    pub program: String,
    pub arguments: Vec<String>,
    /// Empty: the folder of what is in front.
    pub folder: String,
    pub output: ToolOutput,
}

/// What an argument or the folder can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Placeholder {
    File,
    FileDir,
    Selection,
    Host,
    Port,
    Db,
    User,
}

impl Placeholder {
    pub const ALL: [Self; 7] = [
        Self::File,
        Self::FileDir,
        Self::Selection,
        Self::Host,
        Self::Port,
        Self::Db,
        Self::User,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "FILE",
            Self::FileDir => "FILE_DIR",
            Self::Selection => "SELECTION",
            Self::Host => "DATASOURCE_HOST",
            Self::Port => "DATASOURCE_PORT",
            Self::Db => "DATASOURCE_DB",
            Self::User => "DATASOURCE_USER",
        }
    }
}

/// A program and its arguments on one line, to be read and never to be run.
pub(crate) fn command_line(program: &str, arguments: &[String]) -> String {
    let mut line = quoted(program.trim());
    for argument in arguments {
        line.push(' ');
        line.push_str(&quoted(argument));
    }
    line
}

impl fmt::Display for Placeholder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "${}", self.name())
    }
}

/// Why a tool cannot be kept or run as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolProblem {
    NoName,
    NameTaken,
    NoProgram,
    PlaceholderInProgram,
    /// `$HOME`: there is no placeholder of this name.
    Unknown(String),
    FolderNotFull,
    /// No program can be given a NUL, and a line of the form is one argument.
    ControlCharacter,
    /// The argument at this place looks like it holds a password.
    Secret {
        argument: usize,
    },
}

impl fmt::Display for ToolProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoName => f.write_str("it has no name"),
            Self::NameTaken => f.write_str("another tool has this name"),
            Self::NoProgram => f.write_str("it names no program"),
            Self::PlaceholderInProgram => {
                f.write_str("the program cannot be named by a placeholder")
            }
            Self::Unknown(name) => write!(
                f,
                "there is no placeholder {name} (write $$ for a dollar sign)"
            ),
            Self::FolderNotFull => f.write_str("the working folder is not a full path"),
            Self::ControlCharacter => f.write_str("it holds a line break or a NUL character"),
            Self::Secret { argument } => write!(
                f,
                "argument {} looks like it holds a password or token",
                argument + 1
            ),
        }
    }
}

/// What a program is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    pub arguments: Vec<String>,
    pub folder: Option<String>,
    /// The program and its arguments on one line, to be read and never to be run.
    pub shown: String,
}

/// Why a tool does not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotExpanded {
    Unknown(String),
    Missing {
        placeholder: Placeholder,
        why: String,
    },
}

enum Piece {
    Text(String),
    Value(Placeholder),
}

/// The text cut at its placeholders; `Err` is a `$…` that is none.
fn pieces(text: &str) -> Result<Vec<Piece>, String> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('$') {
        plain.push_str(before);
        if let Some(after) = after.strip_prefix('$') {
            plain.push('$');
            rest = after;
            continue;
        }
        let (name, written, after) = match after.strip_prefix('{') {
            Some(inside) => match inside.split_once('}') {
                Some((name, after)) => (name, format!("${{{name}}}"), after),
                None => return Err(format!("${after}")),
            },
            None => {
                let end = after
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(after.len());
                let (name, after) = after.split_at(end);
                (name, format!("${name}"), after)
            }
        };
        let found = Placeholder::ALL.into_iter().find(|p| p.name() == name);
        let placeholder = found.ok_or(written)?;
        if !plain.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut plain)));
        }
        out.push(Piece::Value(placeholder));
        rest = after;
    }
    plain.push_str(rest);
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    Ok(out)
}

/// The two names of one tool.
pub fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn is_full_path(path: &str) -> bool {
    let drive =
        |b: &[u8]| matches!(b, [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    path.starts_with('/') || path.starts_with("\\\\") || drive(path.as_bytes())
}

/// `--password`, `-token`: what follows would be the secret.
fn names_secret(option: &str) -> bool {
    let name = option.trim_start_matches('-').replace('-', "_");
    name.len() < option.len()
        && is_secret_name(&name)
        && !name.starts_with("no_")
        && !["_file", "_id", "_name", "_path"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// The first of `arguments` that looks like it holds a password or token.
pub(crate) fn secret_argument(arguments: &[String]) -> Option<usize> {
    let is_value = |v: &str| !v.is_empty() && !v.starts_with(['-', '$']);
    arguments.iter().enumerate().find_map(|(i, a)| {
        // `--token=x`, and `MYSQL_PWD=x` for `env`.
        let given = a.split_once('=').is_some_and(|(name, v)| {
            let name = name.trim_start_matches('-');
            let is_name = name
                .chars()
                .all(|c| c.is_alphanumeric() || "_-.".contains(c));
            is_name && names_secret(&format!("--{name}")) && is_value(v)
        });
        if given || holds_secret(a) {
            return Some(i);
        }
        let next = arguments.get(i + 1)?;
        (names_secret(a) && !a.contains('=') && is_value(next)).then_some(i + 1)
    })
}

/// Whether a program could take the name for an option or, as `psql` does with a database, for a
/// connection string. A workspace somebody shared can choose these names.
pub fn could_be_misread(placeholder: Placeholder, value: &str) -> bool {
    match placeholder {
        Placeholder::Host | Placeholder::User => value.starts_with('-'),
        Placeholder::Db => value.starts_with('-') || value.contains('=') || value.contains("://"),
        _ => false,
    }
}

impl ExternalTool {
    /// The program and its arguments as they are written, on one line to be read.
    pub fn command_line(&self) -> String {
        command_line(&self.program, &self.arguments)
    }

    /// Whether it can be kept beside tools of the names `others`.
    pub fn check(&self, others: &[&str]) -> Result<(), ToolProblem> {
        if self.name.trim().is_empty() {
            return Err(ToolProblem::NoName);
        }
        if others.iter().any(|o| same_name(o, &self.name)) {
            return Err(ToolProblem::NameTaken);
        }
        if self.program.trim().is_empty() {
            return Err(ToolProblem::NoProgram);
        }
        let texts = [&self.name, &self.program, &self.folder];
        if texts
            .into_iter()
            .chain(&self.arguments)
            .any(|t| t.contains(['\0', '\n', '\r']))
        {
            return Err(ToolProblem::ControlCharacter);
        }
        // A `$` that names no placeholder can be part of a path.
        let in_program = pieces(&self.program).unwrap_or_default();
        if in_program.iter().any(|p| matches!(p, Piece::Value(_))) {
            return Err(ToolProblem::PlaceholderInProgram);
        }
        for argument in &self.arguments {
            pieces(argument).map_err(ToolProblem::Unknown)?;
        }
        match pieces(&self.folder).map_err(ToolProblem::Unknown)?.first() {
            Some(Piece::Text(start)) if !is_full_path(start) => {
                return Err(ToolProblem::FolderNotFull);
            }
            _ => {}
        }
        match secret_argument(&self.arguments) {
            Some(argument) => Err(ToolProblem::Secret { argument }),
            None => Ok(()),
        }
    }

    /// Whether a run needs the value of `p`.
    pub fn uses(&self, p: Placeholder) -> bool {
        self.arguments
            .iter()
            .chain([&self.folder])
            .filter_map(|text| pieces(text).ok())
            .flatten()
            .any(|piece| matches!(piece, Piece::Value(v) if v == p))
    }

    /// Puts in the values, each once: a `$` in one is only text. `value` is asked for what the
    /// tool uses, and answers why there is none.
    pub fn expand(
        &self,
        value: impl Fn(Placeholder) -> Result<String, String>,
    ) -> Result<Expanded, NotExpanded> {
        let fill = |text: &str| -> Result<(String, String), NotExpanded> {
            let (mut all, mut shown) = (String::new(), String::new());
            for piece in pieces(text).map_err(NotExpanded::Unknown)? {
                match piece {
                    Piece::Text(t) => {
                        all.push_str(&t);
                        shown.push_str(&t);
                    }
                    Piece::Value(placeholder) => {
                        let v = value(placeholder)
                            .map_err(|why| NotExpanded::Missing { placeholder, why })?;
                        if placeholder == Placeholder::Selection {
                            shown.push_str(&cut(&v));
                        } else {
                            shown.push_str(&v);
                        }
                        all.push_str(&v);
                    }
                }
            }
            Ok((all, shown))
        };
        let mut arguments = Vec::with_capacity(self.arguments.len());
        let mut shown = quoted(self.program.trim());
        for argument in &self.arguments {
            let (all, short) = fill(argument)?;
            arguments.push(all);
            shown.push(' ');
            shown.push_str(&quoted(&short));
        }
        let folder = fill(&self.folder)?.0;
        Ok(Expanded {
            arguments,
            folder: (!folder.is_empty()).then_some(folder),
            shown,
        })
    }
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(SHOWN_SELECTION) {
        Some((at, _)) => format!("{}…", text.get(..at).unwrap_or_default()),
        None => text.to_string(),
    }
}

/// One word of a line to be read. Within quotes `"` and `\` have a `\` before them, so no word
/// looks like two, and characters that are not seen are written out.
fn quoted(text: &str) -> String {
    let plain = |c: char| c != ' ' && c != '"' && c != '\'' && !is_hidden(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_owned();
    }
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{}\"", with_hidden_shown(&escaped))
}

#[cfg(test)]
mod tests;
