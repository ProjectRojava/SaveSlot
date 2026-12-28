# Phase 18: v0.10 "Release": hardening and launch

| | |
|---|---|
| **Status** | Approved 2026-12-27. 18.1 to 18.6 are built; 18.7 waits for the owner's word |
| **Milestone** | v0.10.0 |
| **Depends on** | Phases 9–17, including [17f–17l](#before-the-freeze-phase-17f17l), which are built and on the `v0.10` branch |
| **Unblocks** | v0.11 |
| **Size** | M |
| **Roadmap refs** | [§9 Performance budgets](../../roadmap.md#9-performance-budgets-for-v010), [§10 Quality](../../roadmap.md#10-quality-and-testing-strategy), [§11 Release engineering](../../roadmap.md#11-release-engineering-and-distribution) |
| **Feature IDs** | None. Features are frozen |

## Goal

Ship v0.10.0 with what is on the branch today: tested on the servers people run now, able to live with the files of later versions, honest about what was not checked.

The first version of this plan also promised signing, automatic updates, five package formats, a documentation site and audits on three systems. Nothing of that exists, and most of it needs accounts, certificates or machines that only the owner can provide. It moves out (see [Moved to later](#moved-to-later)), so that v0.10 does not wait for it.

## Where v0.10 stands

- 17f–17l are built, reviewed and pushed. There are no open issues on GitHub.
- CI and Integration passed on Linux, macOS and Windows for `9affbb5`. For `5514c99`, the rework of the screens, they were still running when this was written.
- **The scheduled slow tests are not known to pass.** On `main` they failed in each of their last four finished runs. The causes seen in the last one are MySQL 9 (`MD5`), views of PostgreSQL 15, a column type that CockroachDB v26.3 cannot change, and MariaDB 10.11 through a proxy. v0.10 has fixes that should cover the first three, and one for MariaDB sign-in that may cover the fourth. The rewritten weekly run has never finished on v0.10.
- **The tested servers are behind.** PostgreSQL 19 and MariaDB 12.3 have images, and no test runs on them. The roadmap still says PostgreSQL 14, which no longer gets fixes, and the README says 15 to 18.
- Only some of the performance budgets have a test. Start time and memory at rest have never been measured.
- The app was never used in a real window on Windows or Linux for this release, and the reworked screens not on macOS either.

## In scope

- The promises that later versions depend on, and tests that keep them
- Servers and slow tests; performance numbers; a security review
- Documents, a release candidate, the release

## Out of scope

- New features. A fix goes in if it is a blocker, or small and safe.
- Everything under [Moved to later](#moved-to-later).

## Before the freeze: Phase 17f–17l

All are built. Their check boxes were never ticked; that happens in 18.1, each against its test.

[17f DDL folders](phase-17f-ddl-data-sources.md) · [17g run configurations](phase-17g-run-configurations.md) · [17h import from other tools](phase-17h-import-from-other-tools.md) · [17i keymaps](phase-17i-keymaps.md) · [17j themes](phase-17j-themes.md) · [17k external tools and settings archive](phase-17k-external-tools-and-settings-export.md) · [17l recorded PL/pgSQL runs](phase-17l-plpgsql-debugger.md)

## Work breakdown

### 18.1 Freeze

- [x] `cargo update` in a commit of its own (ADR-078), then the full test suite.
- [x] Go through the boxes and acceptance criteria of 17f–17l. Tick what a test or a picture proves; write down what is missing. A gap is fixed here or goes to [phase 21](../v0.11/phase-21-carry-over-and-release.md).
- [x] Bring the roadmap (§3.1, §10, §11, §12), `docs/README.md` and phase 21 in line with this plan.
- [x] Label `release-blocker`: lost or silently wrong data, a security problem, a crash in a core workflow, a way around read-only or a guard rail, a budget missed by more than 10%.

### 18.2 What cannot be changed after v0.10

Later versions must read what v0.10 writes, and v0.10 must behave when it meets their files. The second half can only be done now.

- [x] **ADR-107: what stays stable from v0.10.** File formats, action names, the variables and helpers of extractor templates, and the command-line flags. Of the flags only `--verbose` and `--perf` exist; the roadmap's `saveslot [path] [--data-source name]` was never built and is taken out of it.
- [x] **Example files of v0.10,** one of every kind, kept as tests: settings, connections, keymap, run configurations, tools, code style, inspections, live templates, an extractor, a theme, the settings archive, `.saveslot/` of a workspace, and `saveslot.db`. The upgrade test today covers settings, connections and the database only.
- [x] **Action names** in a list of their own. A test fails if one disappears without an alias.
- [x] **Extractor templates:** a template that uses every documented variable and helper, with its expected output. `docs/user/extractors.md` still names only three databases for `dialect`; check it against MySQL and MariaDB.
- [x] **A workspace shared by someone on v0.11:** v0.10 leaves out a data source of a kind it does not know, says so by name, shows the others and does not write the file. Test it with a made-up database kind, and fix what fails.
- [x] Phase 21 says that v0.10 skips an unknown connection in `connections.toml`. It does not: ADR-096 decided that SaveSlot stops and names the version needed. Correct phase 21.

### 18.3 Servers and slow tests

- [x] PostgreSQL 19 in the integration and weekly runs, and in the recording tests. MariaDB 12.3 in the weekly run. Fix what they turn up.
- [x] README, roadmap and user docs name the same versions: PostgreSQL 15 to 19 (14 is recorded and described where it works, but not promised), CockroachDB v26.3 and v26.4, MySQL 8.0, 8.4 and 9, MariaDB 10.11, 11.8 and 12.3.
- [x] **One complete green weekly run on the release code.** GitHub starts it by hand only under the file name `main` knows, so it runs from a temporary branch, as on 25 December. The branch is deleted afterwards. *Done 2026-12-28: [every job green](https://github.com/ProjectRojava/SaveSlot/actions/runs/52252185666), branch deleted.*
- [x] The app's UI suite three times in a row without a failure. *Done 2026-12-28: 994 tests, three times in a row, against a fresh CockroachDB. On a CockroachDB that has run for months, the administration views can take longer than the 15 seconds a test waits.*
- [x] Fuzzing: the keymap, theme and import readers read files from elsewhere and have no fuzz target. Add one for each that is worth it; 30 minutes for each target, old and new. *Done: keymap and imports have a target, themes a property test. 30 minutes each for lexer, parser, formatter, keymap and imports found nothing.*
- [x] Not covered, and the README keeps saying so: Amazon RDS, Google Cloud SQL, Azure, Neon, Supabase, CockroachDB Cloud.

### 18.4 Performance

- [x] `docs/perf/v0.10.md`: every budget of roadmap §9 with its number, how it was measured and on which machine, in a release build. A budget that cannot be measured is listed as such. *Done: [perf/v0.10.md](../../perf/v0.10.md). All are met. The owner changed the one for CSV imports, which could not be reached ([why](../../perf/v0.10.md#the-budget-that-changed)).*
- [x] Start time with a saved model of 10,000 objects, memory at rest with 3 data sources and 20 tabs, and reading 10,000 tables. These have no number yet.
- [x] Recording: a run that reaches the limit of 10,000 steps, its memory, and how long a step in the tab takes.
- [x] Two hours of scripted use on macOS (open and close tabs, query, edit, export, record): memory, open files and sessions stay flat within 5%. *Done 2026-12-28: memory 3.5% higher in the second hour, open files unchanged.*

### 18.5 Security review

- [x] A fresh reviewer goes through what is new since v0.9: imports from other tools, the settings archive, external tools, shared run configurations, theme files, and recorded runs, which must always roll back. The questions: where a secret can end up, what a file from someone else can start, what gets around read-only. *Done; what was found is fixed, except two readings of very large files from somebody else that are slow in the background.*
- [x] After a full UI run, search the config, data and log folders for each test password.
- [x] `cargo deny check` passes. Each exception in `deny.toml` and each crate named in `SECURITY.md` is still right.
- [x] `THIRD-PARTY-NOTICES.md` made again.

### 18.6 Documents

- [x] README: what is new, versions, limits. `SECURITY.md` and `docs/user/install.md` still say what is true about unsigned builds.
- [x] Read every user page whose feature changed since v0.9 beside the app. *Done against the texts and the code of the app; in a real window in 18.7.*
- [x] A page **Coming from another tool**: DataGrip, DBeaver, pgAdmin and Beekeeper Studio, with what is called differently, the keymap to choose and how to import connections.
- [x] Changelog: the `Unreleased` section has over 130 entries. Shorten it to what a user of v0.9 will notice, put related fixes together, and begin with two sentences on the release. A file from v0.10 that v0.9 cannot read stays a clear warning.

### 18.7 Release candidate

- [ ] Version `0.10.0-rc.1`. First the release workflow as a rehearsal (it builds, and publishes nothing), then the tag. That makes a draft on GitHub, which the owner publishes as a pre-release.
- [ ] The downloaded files, not a local build: checksums, the app starts, version and icon are right. On this Mac in a real window: the workflows of the [test plan](../../testing/beta-test-plan.md), every feature of 17f–17l, all 34 reworked screens, light and dark.
- [ ] Upgrade on a **copy** of real v0.9 folders, through `SAVESLOT_CONFIG_DIR` and `SAVESLOT_DATA_DIR`. Never on the owner's own files.
- [ ] Windows and Linux: CI runs the tests there. If the owner or a tester can start the candidate, the result is written down; if not, it is listed as "not run".
- [ ] By keyboard only: connect, browse, query, edit, export, and the new screens. VoiceOver on the same path. The README's accessibility note then says what was checked.
- [ ] `docs/testing/results-0.10.0.md` holds the result of each point, with "not run" where that is so.
- [ ] A blocker means a fix and another candidate. **v0.10.0 follows the first candidate without a new blocker.**

### 18.8 Release

- [ ] Version `0.10.0`, date in the changelog, description of [pull request 19](https://github.com/ProjectRojava/SaveSlot/pull/19).
- [ ] `v0.10` into `stage`, `stage` into `main`, tag `v0.10.0`, as for v0.9. The owner reads the draft and publishes it.
- [ ] The example files written by the real v0.10.0 join the upgrade tests.
- [ ] The weekly run, now on `main`, passes.
- [ ] Phase docs marked complete, on the owner's word.

## Order

18.1 first, then 18.2 to 18.6. 18.2 and 18.3 come before the others, because they can lead to changes in the code. 18.7 needs all of them. In 18.7 and 18.8, a merge, a tag and a publication each wait for the owner's word.

## Acceptance criteria

1. No open `release-blocker`, and one candidate that brought no new one.
2. CI, Integration and one complete weekly run are green on the released code, PostgreSQL 19 and MariaDB 12.3 included.
3. Files of every release from 0.3 to 0.9 open with nothing lost. The v0.10 example files are tests. A workspace with an unknown kind of data source keeps the others.
4. Each performance budget has a number or a stated reason why not; none is missed by more than 10%.
5. The security review has no open point that counts as a blocker.
6. The results file says for each system what was done and what was not.

## Moved to later

| What | What it waits for |
|---|---|
| Signed and notarized macOS builds, a disk image | A paid Apple developer account, in the owner's name |
| Signed Windows builds and an installer | A certificate, or a signing programme for open source that accepts SaveSlot |
| Automatic updates | Signed builds first, and a key that the owner keeps offline |
| Homebrew, winget, Flathub, AUR, `.rpm`, AppImage | Signed builds on macOS and Windows; accounts in the project's name |
| A preview channel with nightly builds | Automatic updates |
| A documentation site | A decision on its address. The pages are on GitHub today |
| Two identical builds in CI, a list of parts for each release (SBOM) | Nothing; no user has asked |
| Audits with NVDA and Orca, performance on Windows and Linux machines | Machines and testers |

They become candidates in [phase 21.1](../v0.11/phase-21-carry-over-and-release.md#211-carry-over-from-v010). Signing comes first, because the others build on it. Until then the builds stay unsigned, and the release notes and the install page say so.

## Risks

- **A new server version breaks something large.** PostgreSQL 19 is the likeliest. If a fix does not fit, v0.10 ships with that version named as not supported yet.
- **The weekly run finds a rare mismatch in schema compare.** Its random schemas have done that before. If a script can lose data, it is a blocker; if a compare only reports too much, it is a known limit.
- **Shortening the changelog loses something people need.** Every removed entry is still in the Git history, and every change to a file format stays.

## Definition of done

`v0.10.0` is tagged and published on GitHub. The roadmap marks it as shipped and points to v0.11, with phase 21.1 filled in.
