//! The text of `tools.toml`. A change touches one entry, and of that only what is different, so
//! comments and unknown keys stay.

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value, value};

use super::{ExternalTool, ToolOutput, same_name};
use crate::workspace::{FormatError, last_position, set_positions};

/// The version of the form.
pub const TOOLS_VERSION: u32 = 1;
/// The oldest SaveSlot that reads this form.
pub const TOOLS_NEEDS: &str = "0.10.0";

const ENTRIES: &str = "tool";
const CONSOLE: &str = "console";
const TASKS: &str = "tasks";

/// `tools.toml`, kept as the document it was read from.
#[derive(Debug, Clone)]
pub struct ToolsDoc {
    doc: DocumentMut,
}

impl Default for ToolsDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolsDoc {
    pub fn new() -> Self {
        let mut doc = DocumentMut::new();
        doc["version"] = value(i64::from(TOOLS_VERSION));
        doc["needs"] = value(TOOLS_NEEDS);
        Self { doc }
    }

    /// Tools that stand in another file.
    pub(crate) fn of(entries: ArrayOfTables) -> Self {
        let mut doc = DocumentMut::new();
        doc.insert(ENTRIES, Item::ArrayOfTables(entries));
        Self { doc }
    }

    pub fn parse(text: &str) -> Result<Self, FormatError> {
        let doc: DocumentMut = text
            .parse()
            .map_err(|e: toml_edit::TomlError| FormatError::from_toml(text, &e))?;
        // Read as if it were empty, a change would seem to be saved and not be there.
        if doc.get(ENTRIES).is_some_and(|e| !e.is_array_of_tables()) {
            return Err(FormatError {
                line: None,
                message: format!("`{ENTRIES}` is not a list of [[{ENTRIES}]]"),
            });
        }
        Ok(Self { doc })
    }

    fn entries(&self) -> impl Iterator<Item = &Table> {
        self.doc
            .get(ENTRIES)
            .and_then(Item::as_array_of_tables)
            .into_iter()
            .flat_map(ArrayOfTables::iter)
    }

    /// The tools in file order, and what is wrong with the file, to be shown.
    pub fn tools(&self) -> (Vec<ExternalTool>, Vec<String>) {
        let mut tools: Vec<ExternalTool> = Vec::new();
        let mut notes = Vec::new();
        for table in self.entries() {
            let read = read(table).and_then(|tool| {
                let others: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
                tool.check(&others).map_err(|e| e.to_string())?;
                Ok(tool)
            });
            match read {
                Ok(tool) => tools.push(tool),
                Err(why) => {
                    let name = table.get("name").and_then(Item::as_str).unwrap_or("?");
                    notes.push(format!("{name}: left out, because {why}."));
                }
            }
        }
        (tools, notes)
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.entries().position(|t| {
            t.get("name")
                .and_then(Item::as_str)
                .is_some_and(|n| same_name(n, name))
        })
    }

    /// Writes `tool` over the one named `was`, or the one of its own name, or behind the others.
    pub fn set(&mut self, was: Option<&str>, tool: &ExternalTool) {
        let position = was
            .and_then(|was| self.position(was))
            .or_else(|| self.position(&tool.name));
        let all = self
            .doc
            .entry(ENTRIES)
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
        let Some(all) = all.as_array_of_tables_mut() else {
            return;
        };
        match position.and_then(|i| all.get_mut(i)) {
            Some(entry) => write(entry, tool),
            None => {
                let mut entry = Table::new();
                write(&mut entry, tool);
                let end = all.iter().filter_map(last_position).max();
                set_positions(&mut entry, end);
                all.push(entry);
            }
        }
    }

    pub fn remove(&mut self, name: &str) {
        if let Some(at) = self.position(name)
            && let Some(all) = self
                .doc
                .get_mut(ENTRIES)
                .and_then(Item::as_array_of_tables_mut)
        {
            all.remove(at);
        }
    }

    pub fn to_text(&self) -> String {
        self.doc.to_string()
    }
}

fn read(t: &Table) -> Result<ExternalTool, String> {
    let text = |key: &str| match t.get(key) {
        None => Ok(String::new()),
        Some(item) => item
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("`{key}` is not a text")),
    };
    let output = match text("output")?.as_str() {
        "" | TASKS => ToolOutput::Tasks,
        CONSOLE => ToolOutput::Console,
        other => return Err(format!("there is no output `{other}`")),
    };
    let arguments = match t.get("arguments") {
        None => Vec::new(),
        Some(item) => item
            .as_array()
            .and_then(|all| {
                all.iter()
                    .map(|v| v.as_str().map(str::to_string))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or("`arguments` is not a list of texts")?,
    };
    Ok(ExternalTool {
        name: text("name")?.trim().to_string(),
        program: text("program")?,
        arguments,
        folder: text("folder")?,
        output,
    })
}

fn write(t: &mut Table, tool: &ExternalTool) {
    let old = read(t).ok();
    let mut put = |key: &str, same: bool, new: Option<Value>| {
        if same && t.contains_key(key) {
            return;
        }
        let Some(mut new) = new else {
            t.remove(key);
            return;
        };
        if let Some(old) = t.get(key).and_then(Item::as_value) {
            *new.decor_mut() = old.decor().clone();
        }
        match t.get_mut(key) {
            Some(item) => *item = Item::Value(new),
            None => {
                t.insert(key, Item::Value(new));
            }
        }
    };
    let same = |is: fn(&ExternalTool, &ExternalTool) -> bool| {
        old.as_ref().is_some_and(|old| is(old, tool))
    };
    let some = |s: &str| (!s.is_empty()).then(|| Value::from(s));
    let list: Array = tool.arguments.iter().map(String::as_str).collect();
    put("name", same(|a, b| a.name == b.name), some(&tool.name));
    put(
        "program",
        same(|a, b| a.program == b.program),
        some(&tool.program),
    );
    put(
        "arguments",
        same(|a, b| a.arguments == b.arguments),
        (!list.is_empty()).then_some(Value::Array(list)),
    );
    put(
        "folder",
        same(|a, b| a.folder == b.folder),
        some(&tool.folder),
    );
    put(
        "output",
        same(|a, b| a.output == b.output),
        (tool.output == ToolOutput::Console).then(|| Value::from(CONSOLE)),
    );
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
