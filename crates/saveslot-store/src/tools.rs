//! `tools.toml`, the external tools of this computer (ADR-104). The form is
//! `saveslot_core::external_tool`'s; this module reads and changes the file, always as it is now.

use std::fs;
use std::io::ErrorKind;

use saveslot_core::external_tool::{ExternalTool, TOOLS_NEEDS, TOOLS_VERSION, ToolsDoc};
use saveslot_core::workspace::check_secrets;

use crate::fsutil::atomic_write;
use crate::newer::Format;
use crate::{Store, StoreError};

pub(crate) const FORMAT: Format = Format {
    file: "tools.toml",
    version: TOOLS_VERSION,
    needs: TOOLS_NEEDS,
};

#[derive(Debug, Default, PartialEq)]
pub struct LoadedTools {
    pub tools: Vec<ExternalTool>,
    /// What is wrong with the file, to be shown.
    pub notes: Vec<String>,
}

impl Store {
    /// The external tools. Never fails, and never moves a damaged file.
    pub fn load_tools(&self) -> LoadedTools {
        let unused = |note: String| LoadedTools {
            tools: Vec::new(),
            notes: vec![note],
        };
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return unused(newer.to_string());
        }
        match fs::read_to_string(self.config_dir.join(FORMAT.file)) {
            Ok(text) => match ToolsDoc::parse(&text) {
                Ok(doc) => {
                    let (tools, notes) = doc.tools();
                    LoadedTools { tools, notes }
                }
                Err(e) => unused(format!("tools.toml cannot be read: {e}")),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => LoadedTools::default(),
            Err(e) => unused(format!("tools.toml cannot be read: {e}")),
        }
    }

    pub fn change_tools(&self, change: impl FnOnce(&mut ToolsDoc)) -> Result<(), StoreError> {
        if let Some(newer) = self.newer_config_file(&FORMAT) {
            return Err(StoreError::Newer(newer));
        }
        let path = self.config_dir.join(FORMAT.file);
        let mut doc = match fs::read_to_string(&path) {
            Ok(text) => ToolsDoc::parse(&text)
                .map_err(|e| StoreError::Invalid(format!("tools.toml cannot be read: {e}")))?,
            Err(e) if e.kind() == ErrorKind::NotFound => ToolsDoc::new(),
            Err(e) => return Err(e.into()),
        };
        let before = doc.to_text();
        change(&mut doc);
        let text = doc.to_text();
        if text == before {
            return Ok(());
        }
        check_secrets(FORMAT.file, &text).map_err(|found| {
            StoreError::Invalid(format!(
                "tools.toml was not written: {} looks like {}.",
                found.key, found.what
            ))
        })?;
        atomic_write(&path, text.as_bytes(), true)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("cfg"), d.path().join("data"));
        (d, s)
    }

    fn tool(argument: &str) -> ExternalTool {
        ExternalTool {
            name: "Lint".into(),
            program: "lint".into(),
            arguments: vec![argument.into()],
            ..ExternalTool::default()
        }
    }

    #[test]
    fn tools_are_kept() {
        let (_d, s) = store();
        assert_eq!(s.load_tools(), LoadedTools::default());
        s.change_tools(|_| {}).unwrap();
        assert!(!s.config_dir.join("tools.toml").exists());
        s.change_tools(|doc| doc.set(None, &tool("$FILE"))).unwrap();
        assert_eq!(s.load_tools().tools, [tool("$FILE")]);
        s.change_tools(|doc| doc.remove("lint")).unwrap();
        assert_eq!(s.load_tools(), LoadedTools::default());
    }

    #[test]
    fn a_damaged_file_is_named_and_left_alone() {
        let (_d, s) = store();
        fs::create_dir_all(&s.config_dir).unwrap();
        let path = s.config_dir.join("tools.toml");
        fs::write(&path, "[[tool]\n").unwrap();
        assert!(s.load_tools().notes[0].starts_with("tools.toml cannot be read"));
        assert!(s.change_tools(|doc| doc.set(None, &tool("x"))).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "[[tool]\n");
    }

    #[test]
    fn a_password_in_an_argument_is_not_written() {
        let (_d, s) = store();
        let e = s
            .change_tools(|doc| doc.set(None, &tool("--password=hunter2")))
            .unwrap_err()
            .to_string();
        assert!(e.contains("a password") && !e.contains("hunter2"), "{e}");
        assert!(!s.config_dir.join("tools.toml").exists());
    }
}
