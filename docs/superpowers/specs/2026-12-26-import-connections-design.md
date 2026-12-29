# Import connections from other tools

Phase 17h (CN-15). Size: a project. It adds a dialog on the connection list and readers for three
tools: **DBeaver**, **DataGrip** and **Beekeeper Studio**.

Decisions marked **(owner)** were made by the owner. The rest are our calls, open to correction.

## Intent

People who switch to SaveSlot should not have to type every connection again, and should not have to
trust it with the passwords another tool keeps.
(Assumption: the phase doc gives the goal; the reason is our reading of it.)

## Goals

- Bring over all connections of a tool in one step, after a preview.
- Never read, decrypt or keep a password.
- An imported connection reaches the same server as in the other tool, and never with weaker TLS.
- Everything that was left out is said, with the reason.

Not goals: passwords, SSH tunnels, saved queries, history or drivers; keeping the two tools in step;
exporting to them; other tools.

It would be a failure if an imported connection reached a **different** database than its name says.

## Approaches

**Tools (owner):** DBeaver, DataGrip and Beekeeper Studio.

**DBeaver's user names.** DBeaver keeps them in the same encrypted file as the passwords
(`credentials-config.json`), so `data-sources.json` has none, and SaveSlot cannot save a server
connection without a user.

1. **Typed in the preview (owner).** One by one, or once for all
   ticked rows without a user. The encrypted file is never opened.
2. **Decrypt the file for the user names only.** Less typing, but the file is one block: every password
   would be in SaveSlot's memory, and phase 17h rules it out.
3. **Start with DataGrip and Beekeeper Studio.** Both keep user names readable. Leaves out the tool most
   people come from.

**Screens.** A preview with a tick per connection, rather than importing everything and tidying up
later: a wrong connection is easier to see in a list than to find afterwards.

## What each tool keeps

| | DBeaver | DataGrip | Beekeeper Studio |
|---|---|---|---|
| File | `data-sources.json`, and `data-sources-*.json` beside it | `dataSources.xml`, with `dataSources.local.xml` beside it | `app.db`, an SQLite database |
| Address | host, port, database, or a JDBC URL | a JDBC URL | host, port, database, socket |
| User name | encrypted | in either file | readable |
| Folder | `folder` | `group-name` | `connection_folder`, nested |
| TLS | handlers `postgre_ssl`, `mysql_ssl` | `ssl-config` in the local file | `ssl`, three file paths, `sslRejectUnauthorized` |
| Proxy | handler `socks_proxy`, or a network profile | not carried over | none |
| Passwords | in another file | in the system keychain or KeePass | encrypted columns |

DBeaver's format is taken from its source code and Beekeeper Studio's from its source code. DataGrip's has
no public description: it is taken from another project's sample files, so **the first build step is to
check it against an export of the current DataGrip.**

**Where SaveSlot looks** when the dialog opens, never before:

- DBeaver: `workspace6/General/.dbeaver/` in `~/Library/DBeaverData` (macOS), `~/.local/share/DBeaverData`
  (Linux) or `%APPDATA%\DBeaverData` (Windows).
- DataGrip: the newest `JetBrains/DataGrip*` in the config folder of the system: `options/`, and `.idea/`
  of each project under `projects/`.
- Beekeeper Studio: `beekeeper-studio/app.db` in the config folder of the system.
- On Linux also the Flatpak and Snap folders of each.

**Choose file…** takes any of these files from elsewhere. The tool is told from the content, not the name.

## The dialog

**Import…** stands left of **New connection** on the connection list, on the empty list, and in Find
Action (`ImportConnections`).

```
Import connections                                                      ×
From  [ DBeaver · General (5)                 ▾ ]   Choose file…
Save  (•) On this computer   ( ) In this workspace

 ☑  Name            Goes to                      User          Notes
 ☑  Shop            db.example.com:5432/shop     [          ]  Production
 ☑  Reports         10.0.0.8:3306/reports        [          ]  Proxy user not carried over
 ☐  Billing         localhost:5432/billing       [          ]  Uses an SSH tunnel
 ─  Warehouse       wh.example.com               –             Redshift is not supported
 ─  Local           ~/app.db                     –             You already have it as "App"

 2 connections need a user:  [            ]  Use for all ticked
 Passwords are not imported. SaveSlot asks when you connect.

                                             Cancel    Import 2 connections
```

- **☑** is brought over. **☐** can be ticked, but is not at first. **─** cannot be imported.
- The button counts the ticked rows. While a ticked row has no user it is off, and says why.
- When one place is found it is chosen; with several, the list has them all. With none, the dialog says
  which tools it looked for and offers **Choose file…**.
- After the import the connections are in the list, the first one selected. If anything was left out, a
  report names each connection and each setting with its reason, and can be copied.
- Everything works with the keyboard, and the notes are read out with their row.

## Rules

**Which connections**

1. Imported: PostgreSQL, CockroachDB, TimescaleDB (as PostgreSQL), MySQL, MariaDB and SQLite, by a list
   of driver names. Any other driver is listed as not supported, even if it speaks PostgreSQL's protocol.
2. **An SSH tunnel leaves the row unticked.** Without the tunnel `localhost` is the user's own computer,
   and may well have a database of the same name. Ticked anyway, it is imported without the tunnel, and
   the report says so. The same goes for any other tunnel or network handler SaveSlot does not know.
3. **A target the user already has cannot be imported,** because the list never holds two entries for one
   target. Two rows with the same target: only the first can be ticked. This is judged again as users are
   typed, against the list it is saved in (this computer or the workspace).
4. A name that is taken gets a number: `Shop (2)`.
5. Not importable, with the reason: no address, several hosts in one URL, a variable such as `${host}`, a
   missing SQLite file, a missing certificate file, a DBeaver network profile that is not in the file, a
   connection of a Beekeeper Studio cloud workspace.

**Which settings**

6. **TLS is never weaker than it was.**

   | There | Here |
   |---|---|
   | Off or not set | `prefer` |
   | On, certificate not checked | `require` |
   | Certificate authority checked | `verify-ca`; for MySQL and MariaDB `verify-full`, with a note |
   | Checked with the host name, or no mode given (DBeaver, DataGrip, `ssl=true`) | `verify-full` |
   | Beekeeper Studio, no certificate files | `require`: it does not check then either |
   | Beekeeper Studio, with files | `verify-full`, or `require` if **Reject unauthorized** is off |

   A mode that is not known makes the row not importable. Certificates in a Java key store, or
   pasted into the tool, are not carried over: the mode stays, and the note says to choose the files.
7. A SOCKS proxy is carried over with host and port. Its user name is encrypted, so a note says to add it.
8. DBeaver's type *Production* becomes the Production tag and *Test* becomes Staging. *Development* is what
   DBeaver gives every connection, so it sets nothing. Own colours of DBeaver and Beekeeper Studio become a
   custom colour, but never replace Production.
9. Read-only stays read-only.
10. Folders are kept. A path SaveSlot does not allow (over 8 levels, a name over 64 characters) is cut to
    what fits, with a note.
11. From a URL only host, port, database, user and the TLS settings are taken. Other parameters are named in
    the report **without their values**.
12. Never carried over: start-up SQL, shell commands (DBeaver has both) and password commands. The report
    names them.
13. The password source is the keychain, so SaveSlot asks on the first connect.

**Safety**

14. No password is kept. DBeaver's credentials file and the tools' key files are never opened. Beekeeper
    Studio's encrypted columns are not in the query. A password inside a URL is dropped while it is parsed.
    The report, the log and error messages never quote a URL.
15. The other tool's files are only read. `app.db` is opened read-only, also while Beekeeper Studio runs.
16. Files over 8 MiB (`app.db`: 256 MiB) are refused. XML with a document type is refused.
17. **All or nothing.** The connections are written in one go. If that fails nothing is imported, the dialog
    stays open and says why.
18. In a workspace the rules for shared data sources apply (ADR-085). A row they refuse, such as one with a
    client certificate, says so, and can still be saved on this computer.

## Changed while building

- The list of places has no count beside each: SaveSlot reads a file only when it is chosen.
- The field for all users stays as long as any row came without one, so the keyboard keeps its place.
- Two rows are compared only when both have a user.
- A URL whose password has a `/`, `?` or `#` that was not escaped is refused.
- A `/` in the name of a Beekeeper Studio folder becomes `-`.
- DBeaver's driver properties count, and so do parameters written after the database name. The handlers of a network profile are added to the connection's own; they do not replace them.
- A host must have the form of a name, an address or a socket. Parameters that connect in another way leave the row unticked, and so does a DataGrip source without its entry in `dataSources.local.xml`.
- A parameter after a password in a URL is not named: it may be a piece of the password.
- A PostgreSQL host that is a folder of sockets is imported, because SaveSlot connects to it.

## Parts

- **`saveslot-core::foreign`**: pure. Text of a file, or rows of `app.db`, to a list of
  `Found { profile, folder, notes, state }`, with `state` one of ready, unticked or not importable; the JDBC
  URL reader; judging targets and names against the existing list. New direct dependency `roxmltree`
  0.21, which is already built for GPUI's SVG support.
- **`saveslot-store::foreign`**: where the tools keep their files, reading them with a size limit, and the
  `app.db` query. It names its columns, and leaves out those an older Beekeeper Studio does not have.
- **`saveslot-app::import_connections_dialog`**: the dialog. Files are read off the main thread. The
  connection list gets one function that adds many profiles with a single write, for either place.

An ADR (the next free number) records the rules about passwords, SSH and TLS.

## Tests

- **Unit, per tool:** made-up files of the current and an older version, with each supported engine, an
  unsupported one, folders, each TLS case, SSH, a proxy, a network profile, broken and empty files.
- **Unit:** JDBC URLs (IPv6, no port, several hosts, escaped characters, passwords as a parameter); names
  and targets that are taken; property test: no text makes a reader panic.
- **Unit:** a marker password in every place a file can hold one is in no profile, report or error.
- **Store:** `app.db` with and without a write-ahead log and with missing columns; the file is unchanged.
- **UI:** the preview, a missing user typed once for all, a target that becomes a duplicate as the user is
  typed, import to a workspace, a failed write, the report, keyboard only.
- **By hand:** an import from the current version of each tool, on macOS at least.

No test server is needed: nothing connects.

## Documents

`docs/user/connections.md` (importing, and what is not carried over), `docs/user/interface.md` for the new
button, phase 17h, the roadmap (CN-15), `CHANGELOG.md`.

## Left to the builder

The exact texts, the layout of the report, the values of the named colours, and the order of the readers.
