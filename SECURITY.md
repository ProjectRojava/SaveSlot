# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for a security problem. Report it privately through GitHub:
**Security → Report a vulnerability** on <https://github.com/ProjectRojava/SaveSlot/security/advisories/new>.

Include the SaveSlot version (Help → About), your OS, the database flavor/version, and the steps to reproduce. Please do not include real credentials or customer data.

You will get an acknowledgement within a few days. We aim to fix confirmed issues in the next release and to credit reporters who want it.

## What counts

Things we treat as security issues (and as `release-blocker`s): a password, token or key written to a file, log, crash report or history entry; a TLS mode that silently connects with less verification than the profile asks for; an unintended write to a database; executing or reading something outside what the user asked for.

## Scope notes

- Passwords are stored only in the operating system's keychain (or kept in memory for the session). If no keychain is available SaveSlot says so and does not save the password.
- Release builds are unsigned for now; verify downloads against `SHA256SUMS`.

## Dependency advisories

`cargo deny check` (CI) must pass; `cargo audit` currently reports informational warnings only (no vulnerabilities): the crates `chrono`, `instant`, `paste`, `ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`, `rustls-pemfile` (unmaintained) and `event-listener`, `memmap2`, `rand` (unsound in specific uses). One vulnerability has an exception, on Linux only: `zbus` 5 (RUSTSEC-2026-0724), through which another program of the same user can cut SaveSlot off from the keychain until a restart. It gives no access to data, and no fixed release fits the pinned GPUI yet. `deny.toml` holds the reasons for all exceptions. The unmaintained and unsound crates are pulled in by GPUI and its dependencies, not by SaveSlot's own crates, except `chrono`, which SaveSlot uses too; they are tracked for the next GPUI Kit upgrade (ADR-002). The release procedure repeats both checks.
