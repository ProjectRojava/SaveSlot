# ADR-104: An external tool is a program and a list of arguments, and never gets the password

- **Status:** Accepted (v0.10). Builds on ADR-085 (what a shared folder may not say), ADR-096 (newer files) and ADR-101 (run configurations in search).

## Context

People run formatters, linters and scripts on the SQL file or the server in front of them (CU-5). SaveSlot knows the file, the selection and the server, so it can fill them in. A program started by a database client must not get more than the user meant to give it, and must not start because somebody else's file said so.

## Decision

1. **A tool is a program and a list of arguments.** There is no shell and no line of text to take apart. In Settings, one line is one argument. A line break in a stored argument is refused, because the form could not show it.
2. **Seven placeholders, put in once:** `$FILE`, `$FILE_DIR`, `$SELECTION`, `$DATASOURCE_HOST`, `$DATASOURCE_PORT`, `$DATASOURCE_DB`, `$DATASOURCE_USER`. A `$` inside a value is only text. A placeholder without a value refuses the run and says why; an unknown one is refused when the tool is saved. The program itself cannot be a placeholder.
3. **Never the password.** No placeholder gives it. Variables such as `PGPASSWORD` are taken out of the program's environment. An argument that looks like a secret is not saved.
4. **Only the user's own list,** `tools.toml` in the config folder. A workspace cannot bring a tool, as it cannot bring a password command (ADR-085).
5. **A run is a background task.** Its log shows the command and every line, and **Cancel** ends the program. The other choice is a new console with the output, up to 8 MiB, in which nothing runs.
6. **A program is looked for by full path, or by name** in `PATH` and the usual folders, never in the current folder. An app started from the Dock has a short `PATH`. So the program gets the usual folders and its own at the end of its `PATH`; else a script that was found there would not find `node` beside it.
7. **When the program ends, SaveSlot reads its output for two more seconds,** also after **Cancel**, whatever still prints. A tool that leaves another program running would otherwise never end.
8. **SaveSlot's own log has the name and the exit code only.** Arguments can hold a selection, which is data.
9. **The names are frozen with v0.10:** `[[tool]]` with `name`, `program`, `arguments`, `folder` and `output` (`tasks` or `console`). The name is the identity, without regard to capitals.

## Rejected

- **One line of text for the arguments.** It needs rules for quotes, which differ between systems, and a file name with a quote would break them.
- **A placeholder for the whole address.** It invites a password into it, and programs differ in what they accept.
- **A shared Output window,** as the phase plan had it. Background Tasks already shows a program's lines with **Cancel**.
- **A time limit.** A tool may run for as long as its user likes, and quitting asks first.

## Consequences

- Pipes and redirection need a script of the user's own.
- **Cancel** ends the program SaveSlot started. What that program started may go on.
- With a proxy, host and port are the server's own, and the tool does not go through the proxy.
- The runner is shared with dump and restore. Output that is not UTF-8 no longer stops either.
