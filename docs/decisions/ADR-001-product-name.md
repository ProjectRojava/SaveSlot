# ADR-001: Product name and binary name

- **Status:** Accepted (Phase 0)

## Decision

| Item | Value |
|---|---|
| Product name / window title | **SaveSlot** |
| Binary name | `saveslot` (crate `saveslot-app`, `[[bin]] name = "saveslot"`) |
| Config / data dir name | `SaveSlot` via `directories::ProjectDirs::from("dev", "saveslot", "SaveSlot")` |
| Keychain service name | `dev.saveslot.SaveSlot` (constant `saveslot_store::KEYCHAIN_SERVICE`) |
| Crate prefix | `saveslot-*` |

## Reasoning

"SaveSlot" is already the repository name and the prefix used throughout the design and phase plans. The old
single-crate name `rojava-db-client` is dropped with the iced demo; "Rojava SaveSlot" adds a regional/political
qualifier that makes the binary and paths long without helping users. Names are constants in one place
(`saveslot-store`) so a later rename stays cheap.
