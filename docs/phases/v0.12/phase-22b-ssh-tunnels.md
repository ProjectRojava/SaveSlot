# Phase 22b: SSH tunnels

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22a (SSH ADR, S32, test servers) |
| **Unblocks** | 22c |
| **Size** | L |
| **Feature IDs** | CN-3 |

## Goal

Every session, cancel, export and dump of a data source can run through one or more SSH servers, checked by their host keys. This subphase is the part without a screen: `saveslot-core`, `saveslot-net` and the drivers.

## How it fits together

```
 saveslot-app                 driver runtime (saveslot-pg)
 ┌───────────────┐  asks      ┌──────────────────────────────────────────┐
 │ 22c: dialogs  │◀───────────│ Tunnels: one per data source and route   │
 └───────────────┘  answers   │                                          │
                              │   SSH connection ── hop 1 ── hop 2       │
                              │     ├─ channel ─▶ PostgreSQL session     │
                              │     ├─ channel ─▶ cancel request         │
                              │     ├─ channel ─▶ 127.0.0.1 ─▶ MySQL     │
                              │     └─ channel ─▶ 127.0.0.1 ─▶ pg_dump   │
                              └──────────────────────────────────────────┘
```

## Work

### The saved route (`saveslot-core`)

- [ ] `Transport::Ssh { hops: Vec<SshHop> }`, first hop nearest to this computer, at least one.
- [ ] `SshHop` is either `Server { host, port, user, sign_in }` or `Alias { name }`, a host of `~/.ssh/config`.
- [ ] `SshSignIn`: `Agent`, `KeyFile { path }`, `Password`, `Ask` (whatever the server asks for, such as a one-time code).
- [ ] No secret is in the profile. Passwords and passphrases use keychain ids derived from the profile id and the hop, as the proxy password does today.
- [ ] A new form of `connections.toml`: its format number and `needs` go up together (ADR-096). Older files load unchanged.

### Reading `~/.ssh/config` (`saveslot-core`, pure)

- [ ] Resolve an alias to hops: `Host` patterns with `*`, `?` and `!`, first match wins, `Include`, `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly`, `IdentityAgent`, `ProxyJump`, `UserKnownHostsFile`, and the tokens `%h`, `%p`, `%r`, `%u`, `%d`, `~`.
- [ ] A line that changes **where or how** the connection goes and is not supported (`ProxyCommand`, `Match exec`, `HostKeyAlias`, …) refuses the alias and names the line. Any other line (`ForwardX11`, `Compression`, …) is ignored.
- [ ] Reading does no I/O here: the store hands over the text. A loop in `Include` or `ProxyJump` ends in an error.

### Trusting an SSH server (`saveslot-net`, `saveslot-store`)

- [ ] The key is looked up in the user's `~/.ssh/known_hosts` (only read) and in SaveSlot's own `known_hosts` in the config folder.

| Found | What happens |
|---|---|
| The same key in either file | Connect |
| No key for this host | Ask, showing the key type and SHA-256 fingerprint. **Trust** writes to SaveSlot's own file |
| Another key of the **same type**, in either file | Refuse. There is no "connect anyway"; the message says which file and line holds the old key |
| Only keys of other types | Ask, and say that this host is known by another key |
| `@revoked` | Refuse |

- [ ] Every hop is checked, the inner ones too, before anything secret is sent to it.
- [ ] Nothing is asked in a run without a window (tests, tools): an unknown key is then an error.

### Tunnels (`saveslot-net`)

- [ ] `Tunnels` lives on the `DriverRuntime`. One SSH connection per data source and route, shared by all its sessions and opened by the first. Two sessions that start together wait for the same one.
- [ ] A route that differs in any hop, user or key is another tunnel. Editing a connection never reuses the old one.
- [ ] It closes 30 s after its last user is gone, so a reconnect does not ask for a one-time code again.
- [ ] Keep-alive every 15 s, given up after 3 without an answer. Every user of the tunnel then sees a closed stream and a cause, "the SSH connection to bastion was lost".
- [ ] A refusal is told apart: SSH server not found, not reachable, sign-in failed (with the ways the server accepts), key refused, *the SSH server cannot reach the database*, forwarding forbidden by the server.
- [ ] **Agent forwarding is never offered to a server,** and no channel other than a forwarded connection is opened.

### Questions from inside a connect

- [ ] A connect can need an answer: trust this key, passphrase, password, one-time code. The tunnel sends a `Question` and waits for the answer; closing the dialog cancels the connect.
- [ ] **Waiting for the user does not count towards the connection timeout.** Each network step has the limit instead.
- [ ] A passphrase is used and dropped unless the user chose to keep it. A one-time code is never kept.

### The drivers

- [ ] `ProxyDial` becomes a `Dial` for proxies and tunnels, returning a stream that is no longer a `TcpStream`.
- [ ] **PostgreSQL and CockroachDB:** the stream goes to the driver directly. `cancel_over` has to change: it clones the socket to notice when the server has closed the cancel connection, which a channel does not allow. Wrap the stream so that the end of input can be watched while the driver owns it. The wait, and its limit of 2 s, stay: [ADR-092](../../decisions/ADR-092-statements-wait-for-a-cancel.md) and [ADR-099](../../decisions/ADR-099-late-cancels-on-cockroachdb.md) depend on them.
- [ ] A cancel opens a channel on the SSH connection that is there. It never makes a new one, so it cannot stop at a question.
- [ ] **MySQL and MariaDB:** the existing one-connection `Forwarder` on `127.0.0.1` takes a `Dial`. Another user of this computer could connect to that port first. SaveSlot's own connection then fails, and they still face the database's sign-in. The ADR records this limit.
- [ ] **Dump tools:** the forwarder of ADR-051 takes a `Dial`. While a tool runs, its port is open to other users of this computer, who would still need the database password. The documentation says so.
- [ ] TLS always checks the **database's** name, never `127.0.0.1` or the SSH server.
- [ ] A socket file or SQLite with a tunnel is refused in `validate()`.

## Tests

- **Pure:** `~/.ssh/config` (patterns, order, `Include`, loops, every refused line) and `known_hosts` (hashed names, ports, revoked keys), with property tests and a fuzz target for both readers.
- **`saveslot-net`** against an SSH server inside the test: each sign-in, each row of the trust table, two hops, a shared connection, a dropped connection, 50 channels at once.
- **Conformance:** the whole suite once more through two hops for PostgreSQL, CockroachDB, MySQL and MariaDB, cancel and late cancels included. Run cancel tests more than once.
- **Loss at `COMMIT`:** cut the tunnel between `COMMIT` and its answer. The outcome is ambiguous and nothing is retried.
- **Secrets:** planted passwords, passphrases and codes appear in no log and no file.

## Acceptance

The conformance suite passes through two SSH servers on all four databases. A changed key is refused at either hop. A dump through a tunnel restores to an equal database.

## Risks

- **Throughput:** if one channel holds up the others, exports and dumps get an SSH connection of their own.
- **Servers that allow few channels** (`MaxSessions`): S32 checks whether forwarded connections count. If they do, say so in the error.

## Docs

The SSH ADR, `docs/user/ssh-tunnels.md` (with 22c), CHANGELOG.
