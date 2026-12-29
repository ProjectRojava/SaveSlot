# Phase 22a: Spikes and decisions

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | v0.11 released |
| **Unblocks** | 22b, 22d, 22e |
| **Size** | M |

## Goal

Settle the three decisions the rest of the phase rests on, each tried against real programs and servers first. No product code ships here, apart from test servers and the wider capability set.

## Spikes

### S32: SSH with `russh` (go or no-go)

Tried against OpenSSH servers in Docker, on macOS, Windows and Linux.

- [ ] **Sign-in:** password, key files (Ed25519, ECDSA, RSA; encrypted ones too), the agent (Unix socket, Windows OpenSSH pipe, Pageant), keyboard-interactive with a one-time code, OpenSSH certificates, hardware keys through the agent.
- [ ] **Several hops:** an SSH connection inside a channel of another, three deep.
- [ ] **Host keys:** which parts of `known_hosts` the library reads: hashed names, `[host]:port`, `@revoked`, `@cert-authority`.
- [ ] **Speed:** a 1 GB result through a tunnel against `ssh -L`; many channels at once; what happens to the others when one reader is slow.
- [ ] **Loss:** how soon a dead connection is noticed with keep-alives; what a channel's reader sees.
- [ ] **Cryptography:** SaveSlot builds on `ring`. Check which algorithms `russh` offers with its `ring` feature plus the RSA, AES and Diffie-Hellman ones, and whether that connects to OpenSSH from the oldest supported Ubuntu, RHEL and Amazon Linux.
- [ ] **RSA keys** bring in the `rsa` crate, which `Cargo.lock` does not have today. Check its open advisories against how SaveSlot would use it (signing on the user's own computer), and write the reason into `deny.toml` or leave RSA key files to the agent.
- [ ] Size, compile time and the licences of what comes with it.

**No-go** if agent sign-in fails on a platform, throughput is under half of `ssh -L`, or an advisory without a fix touches the client. Then 22b runs the system's `ssh`, and its wireframes stay the same.

### S33: the cloud tools

- [ ] For `aws`, `gcloud` and `az` on each platform: where installers put them, what they print on success, when the login has expired, when the profile does not exist and when offline. Kept as fixtures.
- [ ] The exact commands, starting from: `aws rds generate-db-auth-token`, `gcloud sql generate-login-token`, `az account get-access-token --resource-type oss-rdbms --output json`. AlloyDB needs its own check.
- [ ] How long each token lasts and where that is read from. AWS documents 15 minutes and Google one hour. Azure's answer carries the time; its documents do not agree on a length.
- [ ] How long each tool takes, cold and warm.
- [ ] **TLS on each service**, with PostgreSQL and with MySQL: which certificate authority signs the server, and whether `verify-full` passes on the name users type. MySQL and MariaDB have no `verify-ca` in SaveSlot. If a service's certificate does not carry its host name, those connections cannot be verified, and a token must not be sent over them (22d).
- [ ] An AWS token is signed for a host and port. Confirm that the database's own address works when the connection goes through a tunnel.

Needs one small database in each cloud, made and paid for by the owner. If that is not wanted, the parts that need one stay marked as unverified, and the feature is labelled *experimental*.

### S34: what the figures cost

- [ ] Run each statement of the [table in 22e](phase-22e-server-figures.md#the-figures) every 5 s for an hour on an idle server and on a busy one with 500 connections: time per read, and the server's CPU with and without.
- [ ] What a role without special rights gets for each figure on PostgreSQL 14 to the latest, CockroachDB, MySQL 8.0, 8.4 and latest, and MariaDB.
- [ ] **CockroachDB:** which figures an ordinary user can read at all. Its internal tables are restricted, and some versions block them unless a setting allows them. Prefer `SHOW` statements. Any figure without a supported source is left out, not worked around.
- [ ] Whether the reads keep serverless databases from pausing: CockroachDB Cloud, Neon, Aurora Serverless.

Result: the final list of figures, and the budget for acceptance criterion 7.

## ADRs

Numbers are taken when the work starts.

- [ ] **SSH tunnels.** Library or program (S32); trust in host keys (own `known_hosts`, the user's file only read); one SSH connection per data source; what of `~/.ssh/config` is honoured and that the rest refuses; no agent forwarding; how questions reach the user from inside a connect.
- [ ] **Passwords that expire.** A provider in place of a stored password; when it is asked again; the cloud tools instead of libraries, replacing roadmap §6.8; clear-text tokens only over verified TLS.
- [ ] **Reading figures on a timer.** The exception to ADR-055: only while the user has an overview open, on a session of its own, with a pause; what is stored, where and for how long.

## Groundwork

- [ ] **`Capabilities` becomes a `u128`.** One bit of the `u64` is free, and this phase needs `CLOUD_SIGN_IN` and `SERVER_FIGURES`. The type is private to the struct, so callers do not change. Skip it if Phase 19 has done it.
- [ ] **Test servers** in `dev/docker-compose.yml`: a first SSH server (`bastion`), a second one reachable only from it, and a PostgreSQL and a MySQL reachable only from the second. Keys are made at start, never committed.
- [ ] Variables `SAVESLOT_TEST_SSH_URL` and `SAVESLOT_TEST_SSH_INNER_URL`. A test whose variable is unset skips itself. `CLAUDE.md` lists them.

## Acceptance

S32 to S34 are written up in `docs/decisions/spikes.md` with a clear go or no-go; the three ADRs are accepted by the owner; the SSH test servers run locally and in CI.

## Docs

The three ADRs, `docs/decisions/spikes.md`, `CLAUDE.md`, CHANGELOG.
