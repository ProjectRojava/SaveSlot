# Phase 22d: Cloud sign-in

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22a (ADR on passwords that expire, S33) |
| **Unblocks** | 22g |
| **Size** | L |
| **Feature IDs** | CN-9 |

## Goal

People sign in to a database on AWS, Google Cloud or Azure with the cloud login they already have. SaveSlot gets a new token whenever it needs one, so nothing breaks when the first one expires.

## Which services

| Sign-in | PostgreSQL | MySQL and MariaDB |
|---|---|---|
| **AWS** | RDS, Aurora | RDS (MySQL, MariaDB), Aurora MySQL |
| **Google Cloud** | Cloud SQL; AlloyDB if S33 confirms the command | Cloud SQL for MySQL |
| **Azure** | Azure Database for PostgreSQL | Azure Database for MySQL |

CockroachDB is not in the list: none of the three signs in to it. Which of these work with a verified certificate is a result of S33, and a combination that does not is left out rather than made less safe.

## Screens

```
┌ Edit connection ──────────────────────────────────────────────────────────┐
│ ● Connection   Security   Route   Session                                 │
├───────────────────────────────────────────────────────────────────────────┤
│ Host          [ mydb.abc123.eu-west-1.rds.amazonaws.com ] Port [ 5432 ]   │
│ User          [ app_user                                ]                 │
│ Password from [ AWS sign-in      ▾ ]                                      │
│                                                                           │
│ AWS profile   [ prod-readonly    ▾ ]                                      │
│ Region        [ eu-west-1        ]   from the host name                   │
│                                                                           │
│ [Check sign-in]                                                           │
│ ✓ Signed in as arn:aws:sts::…:assumed-role/ReadOnly/ana                   │
│   SaveSlot asks the AWS CLI for a new token whenever it needs one.        │
└───────────────────────────────────────────────────────────────────────────┘
```

| Sign-in | Asks for |
|---|---|
| AWS | Profile (from the tool; *Default* first), region (read from an RDS host name, can be changed) |
| Google Cloud | Account (from the tool; *Active account* first) |
| Azure | Tenant (optional), cloud (public, US Government, China) |

When the login has expired, SaveSlot offers the command and does not run it. It can open a browser and change files of the tool:

```
┌ Sign in to AWS again ─────────────────────────────────────────────────────┐
│ Your AWS login for the profile prod-readonly has expired.                 │
│                                                                           │
│   aws sso login --profile prod-readonly                    [Copy]         │
│                                                                           │
│ Run it in a terminal, then try again. Your tabs and unapplied changes     │
│ stay as they are.                                                         │
│                                               [Cancel]  [Try again]       │
└───────────────────────────────────────────────────────────────────────────┘
```

When the tool is missing:

```
│ ✕ SaveSlot could not find the AWS CLI ("aws").                            │
│   It looked in PATH and the usual places. Install it, or choose where     │
│   it is.                                 [Choose…]  [How to install]      │
```

## Work

### A password that can expire (first; useful on its own)

Today `ProfileConnections` reads the password once, and about 20 places copy it.

- [ ] **`Credential`** takes the place of `Option<Secret>` in `connect_in` and everything that calls it: `None`, `Fixed(Secret)`, or `Renewed(provider)`. A connect asks it for a password at the moment it signs in.
- [ ] A renewed password is kept in memory only, and used again until shortly before it expires: 60 s, or a fifth of its life if that is shorter. Several connects that need a new one at the same time wait for **one** run of the tool.
- [ ] If the server refuses a kept token, SaveSlot asks for a new one and tries **once** more. A second refusal is shown. This retry is for signing in only, and never repeats a statement.
- [ ] **Cancel on MySQL:** `KILL QUERY` needs a sign-in of its own, long after the session started. `KillHandle` holds the `Credential`, and a fresh token is made ready before the old one expires **while a statement is running**, so pressing Cancel never waits for a tool.
- [ ] Exports, imports, copies, searches, consoles and dumps use the same `Credential`. A dump's password file is written when the tool starts.
- [ ] The keychain, environment variable, `~/.pgpass` and `~/.my.cnf` stay `Fixed`. **Command** stays as it is too: some commands ask for a fingerprint each time.

### The three tools

- [ ] `AuthSource::Cloud(CloudSignIn)` with `Aws { profile, region }`, `Google { account }`, `Azure { tenant, cloud }`. No secret is saved.
- [ ] `saveslot-core::cloud`, pure, like `pg_tools`: arguments, search order for the program (a chosen path, then `PATH`, then the usual places, since an app started from the Dock has a short `PATH`), and reading the answer against S33's fixtures.
- [ ] `saveslot-store` runs it as it runs *Command*: no shell, no input, a time limit (30 s here, because these tools are slow to start), output never logged.
- [ ] The token's end comes from the answer when it carries one, otherwise from the documented length, less a margin.
- [ ] **AWS:** the token is made for the database's own host and port, also when the connection goes through a tunnel.
- [ ] Errors are told apart: tool not found, not signed in, signed in but not allowed, unknown profile, offline, an answer SaveSlot does not know. A tool's own message is shown only for the kinds S33 showed to be free of secrets.
- [ ] "Signed in, but the database refused the token" lists what to check on that cloud: the database user, the permission to connect (`rds-db:connect` on AWS), and that the server has this kind of sign-in switched on.

### Only over a verified connection

- [ ] Cloud sign-in needs TLS that checks the server (`verify-full`, or `verify-ca` where the engine has it). Choosing it sets `verify-full`. A weaker mode refuses to connect and says why, because whoever holds the token can sign in as the user.
- [ ] MySQL and MariaDB receive the token as a clear-text password. `enable_cleartext_plugin` is turned on for these connections only, and only once TLS has been verified.
- [ ] The certificate authority of RDS is not one computers trust by default. The form says which file is needed and links to the provider's page. SaveSlot does not download it.

### Around it

- [ ] A capability `CLOUD_SIGN_IN` shows the three sources. The UI never asks which engine it is.
- [ ] Workspaces: profile, account and tenant names are saved with a shared data source. Each person can choose another on their own computer, because profile names differ.
- [ ] A workspace from someone else never makes SaveSlot run a chosen program: only the program's *name* is fixed in SaveSlot, and a chosen path is a setting of this computer (ADR-085).
- [ ] Import from other tools: DataGrip's and DBeaver's AWS sign-in is recognised and mapped to a profile where it names one.
- [ ] The list of network features in Settings says that cloud sign-in runs the provider's tool, which uses the network.

## Tests

- **Pure:** arguments and answers for each tool from S33's fixtures, unknown answers included.
- **Stand-in tools:** small programs that print a token good for 5 s, fail like an expired login, hang, or print garbage. With them, on PostgreSQL and MySQL: tabs, reconnect, export and Cancel after the first token has expired; one run of the tool for ten connects at once.
- **Verified TLS:** a token is not sent when TLS is off, unverified, or has the wrong name (checked by what the server received).
- **Secrets:** planted tokens appear in no log, file or error.
- **By hand,** with real accounts: each row of the table above, with an expired login in between. What was not tried is written down.

## Acceptance

With a token that lasts one minute, a session of an hour works without a question: opening tabs, reconnecting, exporting and cancelling a running statement, on PostgreSQL and MySQL.

## Risks

- **A server limits how fast IAM sign-ins may come** (AWS answers with an error). Session restore opens tabs one after another for these connections.
- **The tool is slow** (seconds for `gcloud` and `az`): the token is renewed in the background shortly before it ends, only while the data source is connected and in use.

## Docs

The ADR on passwords that expire, `docs/user/cloud-sign-in.md` (one section per cloud, with the setup on the database's side), `docs/user/connections.md`, roadmap §6.8, CHANGELOG.
