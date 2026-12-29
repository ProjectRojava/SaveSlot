# Phase 22: v0.12 "Real servers": SSH tunnels, cloud sign-in and a live overview

| | |
|---|---|
| **Status** | Draft, for later. Nothing here starts before v0.10 and v0.11 are out. Revise it at v0.11 feature freeze (see [Before starting](#before-starting)) |
| **Milestone** | v0.12.0 |
| **Depends on** | Phase 18 (v0.10 released), Phase 21 (v0.11 released) |
| **Unblocks** | v0.13 |
| **Size** | XL |
| **Roadmap refs** | [§6.8 Networking](../../roadmap.md#68-networking), [§7.1 CN](../../roadmap.md#71-connectivity-and-data-sources-cn), [§7.11 AD](../../roadmap.md#711-administration-and-monitoring-ad), [§8 Security](../../roadmap.md#8-security-privacy-and-safety), [§14.2 v0.12 sketch](../../roadmap.md#142-v012-real-servers-sketch) |
| **Feature IDs** | CN-3 (SSH tunnels), CN-9 (cloud sign-in), both moved here from v0.2; AD-8 (live overview), new |

## Goal

SaveSlot works with the servers people actually run: it **reaches** them behind an SSH server, **signs in** to them on AWS, Google Cloud and Azure without a stored password, and **shows how they are doing** over time. It serves developers and people who run servers alike, on PostgreSQL, CockroachDB, MySQL and MariaDB.

## Why now

- **SSH tunnels and cloud sign-in were planned for v0.2 and never built** ([ADR-012](../../decisions/ADR-012-connected-foundations.md)). No later plan picked them up. Without tunnels, some people cannot use SaveSlot at all.
- **The gap shows more since v0.10.** The import from other tools finds connections with a tunnel and has to leave them unticked ([ADR-102](../../decisions/ADR-102-import-connections-of-other-tools.md)).
- **Today's cloud sign-in breaks after 15 minutes.** The *Command* password source runs once, at connect. When the token has expired, every new tab and reconnect is refused.
- **Nothing in SaveSlot shows change over time.** Activity, locks, settings and top statements show the server now. Phase 15 left "metrics over time" out on purpose.

This order is the owner's choice, made on 2026-12-26. It is a judgement, not a response to user requests: the project had two GitHub issues then, neither about this.

## Goals, non-goals, anti-goals

**Goals**

1. Connect through one or more SSH servers, with the keys, agent and `~/.ssh/config` the user already has.
2. Sign in to RDS, Aurora, Cloud SQL, AlloyDB and Azure databases with the user's own cloud login, for as long as SaveSlot stays open.
3. See a server's vital figures over time on one screen, and get from a figure that climbs to its cause in one click.

**Non-goals for v0.12**

- Alerts, or watching a server while SaveSlot is closed: that needs something that always runs.
- Figures of the machine (CPU, disk, network): the database cannot report them, and an agent or a cloud monitoring API is another product.
- SSH beyond tunnels: no terminal, no file transfer, no remote port forwarding, no agent forwarding.
- A proxy in front of the SSH server, Kerberos (CN-16), Vault as a built-in sign-in.
- Finding databases by listing a cloud account.
- SQLite, DuckDB and DDL folders: they have no server.

**Anti-goals: what would make this a failure even if it works**

- A user reaches the wrong server without noticing, or SaveSlot trusts an SSH server whose key changed.
- The overview becomes the load it is meant to show, or keeps a serverless database awake and running up a bill.
- A figure looks exact when the server did not let SaveSlot see everything.

## What it looks like

The connection form's **Proxy** tab becomes **Route** (22c):

```
┌ Edit connection ──────────────────────────────────────────────────────────┐
│ Connection   Security   ● Route   Session                                 │
├───────────────────────────────────────────────────────────────────────────┤
│ Route   [ SSH tunnel            ▾ ]                                       │
│                                                                           │
│   This computer ──▶ bastion.acme.com ──▶ db.internal:5432                 │
│                                                                           │
│ SSH server   [ bastion.acme.com                 ]  Port [ 22   ]          │
│ User         [ deploy           ]                                         │
│ Sign in with [ SSH agent        ▾ ]   3 keys available                    │
│                                                                           │
│ + Add another SSH server        Use a host from ~/.ssh/config ▾           │
├───────────────────────────────────────────────────────────────────────────┤
│ [Test connection]                               [Cancel]  [Save]          │
└───────────────────────────────────────────────────────────────────────────┘
```

**Password from** gains the three clouds (22d):

```
│ User          [ app_user                                      ]           │
│ Password from [ AWS sign-in      ▾ ]                                      │
│ AWS profile   [ prod-readonly    ▾ ]   Region [ eu-west-1     ]           │
│ ✓ Signed in as arn:aws:sts::…:assumed-role/ReadOnly/ana                   │
│   SaveSlot asks the AWS CLI for a new token whenever it needs one.        │
```

**Overview** is the first of the server's live views (22f):

```
┌ Overview · prod-db ───────────────────────────────────────────────────────┐
│ ● Live, every [10 s ▾]   Last [30 min ▾]            [Pause]  [Refresh]    │
├─────────────────────────────────────┬─────────────────────────────────────┤
│ Connections                84 / 200 │ Transactions per second       1,240 │
│                             ▁▂▃▅▆▇  │  ▃▃▄▃▅▄▃▄▃▄▅▃▄▄▃▄▃▃▄▅▄▃▄▃▄▄▃▄▃▄     │
│  ▁▁▂▂▂▂▃▂▂▂▃▃▂▂▂▃▃▃▄▄▅▅▅▆▆▇         │                                     │
├─────────────────────────────────────┼─────────────────────────────────────┤
│ ▲ Waiting for a lock              6 │ ▲ Longest running statement   6 min │
│  ▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▂▃▅▇          │  ▁▁▁▂▁▁▁▁▂▁▁▁▁▁▁▁▁▁▁▂▃▄▅▆▇          │
│                       Show locks ▸  │                    Show activity ▸  │
└─────────────────────────────────────┴─────────────────────────────────────┘
```

The full wireframes, with their empty, error and paused states, are in the subphases.

## Approaches

The owner chose the scope. These are the planner's picks for how to build it, open to correction until the ADRs of 22a are accepted.

### SSH: a library inside SaveSlot, or the system's `ssh`

| | Trade-off |
|---|---|
| **`russh` in `saveslot-net` (picked; already roadmap §6.8)** | One SSH connection carries every session, so a one-time code is asked once. Bytes go straight into the driver, so no open port for PostgreSQL. Prompts are SaveSlot's own. Cost: SaveSlot must follow `russh` security releases (there were several in 2026) and reads only the common part of `~/.ssh/config` |
| **The system's `ssh -L`** | Everything that works in a terminal works here, hardware keys and `ProxyCommand` included. Cost: prompts need a helper program, errors have to be read from text, and a local port is open to every user of the computer |

`ssh` stays the fallback if spike S32 fails.

### Cloud sign-in: the cloud's own command-line tool, or its library

| | Trade-off |
|---|---|
| **The `aws`, `gcloud` and `az` tools (picked)** | They already handle single sign-on, one-time codes, roles and profiles, and the user usually has them. SaveSlot gains no dependency, no new network traffic and no cloud credentials to protect. Cost: the tool must be installed, and it takes a second or two |
| **The AWS, Google and Azure libraries in SaveSlot** | Nothing to install. Cost: three large dependency trees for one line of text every few minutes, and signing in again after single sign-on expires needs the tool anyway |

This **departs from roadmap §6.8**, which planned token providers inside `saveslot-net`. The provider interface is the same either way, so a library can replace a tool later without a change to saved connections.

### Overview: where the history comes from

| | Trade-off |
|---|---|
| **SaveSlot reads the figures itself while the overview is open (picked)** | Works on every server and version, and needs no setup. Cost: gaps while it is closed |
| **Read history the server keeps** (cloud monitoring, `pg_cron` tables, CockroachDB's time series) | History from before SaveSlot opened. Cost: different for every service, often switched off, and needs more rights |

## What exists today

- Proxies: `Transport::{Direct, Socks5, HttpConnect}` on the profile. PostgreSQL dials through `ProxyDial` and gives the stream to `tokio-postgres`. `mysql_async` takes an address, so it gets a `Forwarder` on `127.0.0.1` that accepts one connection. The dump tools have a forwarder of their own (ADR-051).
- **A cancel through a proxy needs a plain `TcpStream`:** `cancel_over` clones the socket to see when the server has closed it. A channel inside an SSH connection cannot be cloned like that (22b).
- **The password is read once.** `ProfileConnections` keeps it, and about 20 call sites copy it to open more sessions. MySQL's `KillHandle` keeps a copy as well, for the side connection that sends `KILL QUERY`. With a 15-minute token, **Cancel would stop working on MySQL** while a long statement runs (22d).
- `mysql_async` can send a token as a clear-text password (`enable_cleartext_plugin`), which SaveSlot leaves off.
- `AdminTab` has five views, a session of its own, *Auto-refresh* every 5 s and the note about missing rights (`AdminRead`, `needs`).
- [ADR-055](../../decisions/ADR-055-status-bar-latency.md) forbids sending anything to an idle server on a timer. The overview needs a stated exception.
- `Capabilities` is a `u64` with **one free bit**. Phase 19 (DuckDB) may take it first (22a).
- Spikes up to S31 are used. This phase uses S32 to S34.

## Subphases

| Subphase | Scope | Depends on | Size |
|---|---|---|---|
| [22a](phase-22a-spikes-and-adrs.md) | Three ADRs; spikes S32 (`russh`), S33 (cloud tools), S34 (cost of reading figures); test servers | v0.11 | M |
| [22b](phase-22b-ssh-tunnels.md) | Tunnels in `saveslot-net`, host keys, agent and keys, several hops, both drivers, cancel, dump tools | 22a | L |
| [22c](phase-22c-ssh-in-the-app.md) | Route tab, `~/.ssh/config`, the questions SaveSlot asks, lost tunnels, shared and imported connections | 22b | L |
| [22d](phase-22d-cloud-sign-in.md) | A password that can expire; AWS, Google Cloud and Azure sign-in | 22a | L |
| [22e](phase-22e-server-figures.md) | The figures of each database, rates, the sampler, history on this computer | 22a | L |
| [22f](phase-22f-live-overview.md) | The Overview screen, the detail chart, the ways to Activity, Locks and Top statements | 22e | M |
| [22g](phase-22g-release.md) | Reports from v0.11, compatibility, release | all | M |

```mermaid
flowchart LR
    A[22a decisions] --> B[22b tunnels] --> C[22c tunnels in the app]
    A --> D[22d cloud sign-in]
    A --> E[22e figures] --> F[22f overview]
    C --> G[22g release]
    D --> G
    F --> G
```

Three tracks run side by side after 22a, and none needs another. If something has to give:

1. **22b and 22c can ship earlier**, in v0.11, if that release has room. They help people who cannot connect at all.
2. The overview can ship without the detail chart.
3. Of the clouds, AWS comes first. Google Cloud and Azure can follow in a patch release.

## Acceptance criteria

1. PostgreSQL, CockroachDB, MySQL and MariaDB connect through **two** SSH servers with a key from the agent. An unknown server asks once; a server whose key changed is refused.
2. On every one of those routes, **Cancel** stops a running statement, TLS `verify-full` checks the database's own name, and an export and a dump run to the end.
3. When the SSH connection drops, every session of that connection is shown as lost within the keep-alive time, unapplied edits stay, and an interrupted `COMMIT` is reported as ambiguous and never retried.
4. A connection with cloud sign-in still opens tabs, reconnects and cancels after its first token has expired, without a question.
5. No SSH password, passphrase, one-time code or cloud token is found in the config folder, the data folder or the logs after a full run (checked by searching for planted values).
6. The overview shows its figures for all four databases, as a role without special rights too, and says which figures are incomplete.
7. The overview's reads cost less than the budget set by S34, never overlap, and stop when the overview is closed, paused or left alone for 30 minutes.
8. Connections, workspaces and history saved by v0.10 and v0.11 load unchanged.

## Risks

- **`russh` security releases.** Pinned exactly, watched by `cargo-deny`, updated in patch releases. Only the client is used.
- **SSH setups that SaveSlot does not cover.** Each unsupported line of `~/.ssh/config` that changes the route is named, and the connection is refused rather than made in another way.
- **Cloud tools change what they print.** S33 records their output as fixtures. An answer SaveSlot does not recognise is an error that names the tool and its version, never a guess.
- **Cloud accounts for tests.** Real sign-in is a manual check with the owner's accounts. CI uses stand-in tools (22d).
- **Scope.** Three features in one release: see the order above.

## Before starting

Revise this phase at v0.11 feature freeze:

- [ ] Re-read [What exists today](#what-exists-today): v0.10 and v0.11 will have changed it.
- [ ] Check what v0.11 passed on. If the language server moved to v0.12 (Phase 21 risks), it needs a decision: it does not fit beside this phase.
- [ ] Take the next free ADR and spike numbers.
- [ ] Look at the reports about v0.10 and v0.11. If they ask for something else, this plan gives way.

## Definition of done

Acceptance criteria green; `docs/user/ssh-tunnels.md`, `docs/user/cloud-sign-in.md` and `docs/user/server-overview.md` written; the three ADRs accepted; `CONTEXT.md` has the new words (tunnel, SSH server, cloud sign-in, figure, overview); roadmap §7.1 and §7.11 show what shipped.
