# v0.9: transfer, explain, administration and the workspace decisions (16i, 16j, 16k, 17a): design

## Intent

Finish the MySQL and MariaDB half of v0.9 (Phase 16) and settle the decisions the workspace half (Phase 17) rests on. After 16h the schema tools, editor and grid work on both servers; what is left is moving data, reading plans, administering the server, and deciding what a workspace is. v0.9.0 ships Phase 16 and Phase 17 together, so Phase 16 must be done before Phase 17's product work starts.

## What is built

The phase documents are the design; this document adds only the calls made on top of them.

- **16i** [phase-16i-transfer-and-dump.md](../../phases/v0.9/phase-16i-transfer-and-dump.md): type mapping for MySQL and MariaDB against the other engines, a fast load path (`LOAD DATA LOCAL INFILE` when the server allows it, batched `INSERT` otherwise), export, cross-source copy with a client-side compare, dump and restore with `mysqldump`/`mysql` and `mariadb-dump`/`mariadb`.
- **16j** [phase-16j-explain.md](../../phases/v0.9/phase-16j-explain.md): explain requests and plan parsers (MySQL JSON, MySQL tree text, MariaDB JSON) into the normalised `Plan`, safe Explain Analyze for writes, advice rules, fixtures.
- **16k** [phase-16k-administration.md](../../phases/v0.9/phase-16k-administration.md): users and roles, activity and kill, locks, settings, top statements, table maintenance, missing-privilege messages, and the finished `docs/user/mysql-mariadb.md`.
- **17a** [phase-17a-spikes-and-adrs.md](../../phases/v0.9/phase-17a-spikes-and-adrs.md): the workspace ADR, spike S24 (`gix`), spike S25 (`pldbgapi`, stretch). No product code.

Order: 16i, 16j, 16k, 17a (16k opens top statements in a plan, so it needs 16j).

## Goals, non-goals, anti-goals

- **Goals:** each subphase meets its own acceptance section; the parent criteria 4 (copy) and 5 (plan and activity) hold on both engines; docs and ADRs are written as each piece lands.
- **Non-goals:** workspace product code (17b onwards), the PL/pgSQL debugger itself, Group Replication or cluster administration, SSH tunnels.
- **Anti-goals:** a password in a process argument, the environment, history or a log; Explain Analyze that leaves a write applied; a feature that shows up for an engine without its capability; a claim of "verified" for something that was skipped.

## Approaches

How to run the four: **one plan, tasks grouped by subphase, run in order in this session** (chosen), against one plan per subphase and parallel sessions. One plan keeps one ledger and one set of rulings, and 16k depends on 16j anyway. Parallel sessions would collide in `CHANGELOG.md`, `engine.rs` and the test environment.

## Calls made here (open to correction)

1. **The client tools come from the database images already on this machine.** The host has no `mysqldump`, `mysql`, `mariadb-dump` or `mariadb`, but the `mysql:8.4` and `mariadb:11.8` images carry them. Test-only wrapper scripts run them with `docker run --network host`, mounting only the folder that holds the option file and the dump, and the tests point SaveSlot's configured tool folder at the wrappers. Product code is the same as for installed tools. The limit: SaveSlot then starts `docker`, not the tool itself, so cancelling a dump and the process-argument check are proven against the wrapper only; the report says so. A test still skips when neither a tool nor its wrapper is available. The images for MySQL 8.0 and 9 and MariaDB 10.11 are also present, so the other server versions run too. Nothing is downloaded or installed without the owner's yes.
2. **ADR numbering.** 17a's workspace ADR is written as **ADR-085**: ADR-084 is the MySQL lexer and corpus ADR. The doc and CLAUDE.md's "next free number" follow. The 16i/16j/16k decisions go into new ADRs only when they are not already covered by ADR-082/083/075/076.
3. **17a is writing and measuring only.** S24 and S25 get a recorded go or no-go in `docs/decisions/spikes.md`. Adding `gix` or `notify` as workspace dependencies is not part of it; the spike uses a scratch crate that is not committed to the workspace, or a clearly marked benchmark that does not add the dependency to the product crates. ADR-085 stays "proposed" until the owner accepts it.
4. **Version fixtures.** 16j captures plans from MySQL 8.0, 8.4 and 9 and MariaDB 10.11 and 11.8 by starting the compose services for them, and records any version it could not capture.
5. **Safety rules stay as in CLAUDE.md:** passwords only through a `0600` option file that is deleted afterwards; read-only profiles and Explain Analyze of a write are refused before anything runs; nothing is committed or pushed unless asked.

## Left to the builder

Task order inside each subphase, file layout, the exact shape of the plan parsers' `extra` fields, and the privilege names each message mentions.
