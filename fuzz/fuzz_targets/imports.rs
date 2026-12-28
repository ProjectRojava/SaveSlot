#![no_main]
//! Files that come from other tools and other people are read or refused without a panic: the
//! connections of DBeaver and DataGrip, connection strings, a settings file, a workspace. A
//! settings file SaveSlot writes from what it read holds the same again.
use std::path::PathBuf;

use libfuzzer_sys::fuzz_target;
use saveslot_core::ConnectionProfile;
use saveslot_core::archive;
use saveslot_core::foreign::{Places, first_choices, read_datagrip, read_dbeaver};
use saveslot_core::workspace::WorkspaceDoc;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(found) = read_dbeaver(text) {
        first_choices(&found);
    }
    let places = Places {
        home: PathBuf::from("/home/me"),
        project: Some(PathBuf::from("/work")),
    };
    if let Ok(found) = read_datagrip(text, Some(text), &places) {
        first_choices(&found);
    }
    let _ = ConnectionProfile::from_url(text);
    if let Ok(doc) = WorkspaceDoc::parse(text) {
        doc.sources();
        doc.mappings();
        WorkspaceDoc::parse(&doc.to_text()).expect("a written workspace is read");
    }
    if let Ok((archive, _)) = archive::read(text) {
        let _ = archive.check();
        let (again, notes) = archive::read(&archive.to_text()).expect("a written export is read");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(again, archive);
    }
});
