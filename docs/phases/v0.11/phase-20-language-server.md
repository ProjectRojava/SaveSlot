# Phase 20: v0.11 part 2: language server

| | |
|---|---|
| **Status** | Draft. Revise at v0.10 feature freeze, when Phase 21's carry-over is known |
| **Milestone** | v0.11.0 (ships together with Phases 19 and 21) |
| **Depends on** | Phase 11 (language engine), Phase 15 (inspections), Phase 17 (workspaces: file ↔ data source mapping), Phase 18 (stability promises) |
| **Unblocks** | Phase 21 |
| **Size** | L |
| **Roadmap refs** | [§6.5 SQL language engine](../../roadmap.md#65-sql-language-engine), [§13 Q3](../../roadmap.md#13-risks-and-open-questions), [§14 Beyond v0.10](../../roadmap.md#14-beyond-v010) (item 2), [§14.1 v0.11 sketch](../../roadmap.md#141-v011-reach-sketch) |
| **Feature IDs** | None in §7; this is the §14 item `saveslot-lsp` |

## Goal

The SQL language engine runs as a **Language Server Protocol server**, `saveslot-lsp`, so people who write SQL in Zed, VS Code or Neovim get SaveSlot's completion, diagnostics, hover and formatting against their real schemas.

The server is **read-only and offline**. It reads the object models SaveSlot has already cached in `saveslot.db` (ADR-019) and never opens a database connection, reads a password or touches the network. If SaveSlot has never connected to a data source, the server still parses and formats; it just has no schema to complete from.

## In scope

- `saveslot-lsp` crate and a standalone `saveslot-lsp` binary (no GPUI)
- A read-only access path to the cached models in `saveslot-store`
- Language features that need no connection (20.4)
- Thin editor integrations for Zed and VS Code, and setup docs for Neovim and other LSP clients

## Out of scope

- Running SQL, showing results or editing data from the other editor: that is SaveSlot's job, and doing it would put connections and passwords in a second process
- Introspecting a database from the server: models come only from SaveSlot's cache
- Refactorings that change files other than the one being edited (Phase 15's cross-file rename stays in the app)
- JetBrains IDEs (DataGrip covers them)

## Work breakdown

### 20.1 Decisions and spikes

- [ ] **Spike S29: LSP plumbing.** Compare `lsp-server` with `lsp-types` (synchronous, the rust-analyzer approach) and `tower-lsp` (async, needs `tokio`). Criteria: no async runtime in the language path (the language crates stay runtime-free), cancellation of stale requests, incremental document sync, binary size. Measure cold start with a 10k-table model and memory per loaded model.
- [ ] **ADR: language server.** Crate boundary and dependency rule, how the server finds a file's data source, store access while the app is running, model version mismatch, what is never done (connect, read secrets, write anything).

### 20.2 Crate and boundary

- [ ] New crate `saveslot-lsp` → `saveslot-lang`, `saveslot-sql`, `saveslot-model`, `saveslot-core`, `saveslot-store`. It must not depend on `saveslot-pg`, `saveslot-net`, `saveslot-transfer`, GPUI or an async runtime; `scripts/check-deps.sh` enforces this, and `CLAUDE.md` lists the new rule.
- [ ] `saveslot-store` gains a read-only handle: opens `saveslot.db` read-only (WAL lets it read while the app writes), exposes only profiles' non-secret fields and `ModelStore::load_database`. The keychain and password sources are not reachable from this handle.
- [ ] Separate binary in every package (Phase 18 packaging), so editors can start it without starting the app.

### 20.3 Finding the schema for a file

- [ ] Order: the workspace's file ↔ data source/schema mapping (WS-1, WS-2), then the client's settings (`initializationOptions`: profile name, database, schema), then a `search_path`-style default from the profile. The engine's dialect follows the profile.
- [ ] Without a mapping, the server parses with a dialect from settings (default PostgreSQL) and offers no schema completion; a status notification says how to map the file.
- [ ] Watch `saveslot.db` for model updates (SQLite's `data_version`) and reload only the schemas that changed, so a refresh in the app reaches the editor within a second.
- [ ] A cached model written with a newer model version than the server knows is not loaded; the server says to update `saveslot-lsp`. An older version is loaded if the codec reads it (ADR-019).

### 20.4 Language features

- [ ] Completion (keywords, objects, columns, routines, aliases, CTEs), with the ranking from Phase 11.
- [ ] Diagnostics: syntax errors, unresolved names, and Phase 15 inspections that need no connection; quick fixes as code actions.
- [ ] Hover: quick documentation for objects and columns (types, comments, keys); signature help for routines.
- [ ] Go to definition for local names (aliases, CTEs, parameters); for database objects, open a read-only virtual document with the object's DDL from the cached model.
- [ ] Formatting (document and range) with the user's code style (`code-style.toml`, the workspace's if present).
- [ ] Document symbols (statements), folding ranges, semantic tokens.
- [ ] Guard-rail warnings for statements that would be blocked on a production-tagged data source (CN-17), shown as diagnostics only: the server runs nothing.

### 20.5 Editor integrations

- [ ] Zed extension and VS Code extension: start `saveslot-lsp`, pass settings, nothing else. Their source lives in the repo; publishing them to the Zed and VS Code registries is part of Phase 21 and needs the owner's go-ahead.
- [ ] `docs/user/language-server.md`: setup for Zed, VS Code, Neovim (`nvim-lspconfig`), Helix and Emacs (`eglot`).

## Acceptance criteria

1. Completion within the §9 budget on the 10k-table fixture, through the LSP, in Zed and VS Code.
2. With the app connected, a refresh that adds a column makes it appear in the other editor's completion within one second.
3. The server makes no network connection and reads no secret: a test runs it with network access off and a keychain that fails every call, and all features in 20.4 still work.
4. Formatting through the LSP gives the same result as the app's formatter on the formatter corpus.
5. A cached model from a newer model version is refused with the documented message; an older one loads.

## Testing

- Protocol tests over an in-memory connection: request/response snapshots for every feature in 20.4.
- The dependency rule in `scripts/check-deps.sh`, so a later change cannot pull a driver into the server.
- A concurrency test: the app's store writes while the server reads and reloads, with no `SQLITE_BUSY` surfacing to the editor.

## Risks

- **Two processes, one `saveslot.db`**: read-only, WAL and short read transactions keep the app unaffected; the concurrency test covers it.
- **Server and app at different versions** (e.g. the app updated, the editor's binary not): the model version check refuses what it cannot read instead of guessing.
- **Mapping friction**: if a file has no data source, the server is much less useful. The status message and docs must make the mapping one step.
- **Feature drift from the app**: both use the same `saveslot-lang` entry points; no LSP-only analysis code.

## Definition of done

Acceptance criteria green; `docs/user/language-server.md`; the ADR accepted; roadmap §13 Q3 answered with a pointer to this phase.
