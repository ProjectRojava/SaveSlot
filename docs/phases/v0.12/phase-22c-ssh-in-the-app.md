# Phase 22c: SSH tunnels in the app

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22b |
| **Unblocks** | 22g |
| **Size** | L |
| **Feature IDs** | CN-3 |

## Goal

Someone whose database is behind an SSH server sets it up in under a minute, always sees which way a connection goes, and understands what to do when a step fails.

## Screens

### Route tab

The **Proxy** tab is renamed **Route**. It lists: *Direct*, *SSH tunnel*, *SOCKS5 proxy*, *HTTP proxy (CONNECT)*.

```
┌ Edit connection ──────────────────────────────────────────────────────────┐
│ Connection   Security   ● Route   Session                                 │
├───────────────────────────────────────────────────────────────────────────┤
│ Route   [ SSH tunnel            ▾ ]                                       │
│                                                                           │
│   This computer ──▶ bastion.acme.com ──▶ jump-2 ──▶ db.internal:5432      │
│                                                                           │
│ 1  SSH server   [ bastion.acme.com              ]  Port [ 22   ]     [✕]  │
│    User         [ deploy        ]                                         │
│    Sign in with [ Key file      ▾ ]  [ ~/.ssh/id_ed25519    ] [Choose…]   │
│    Passphrase   [ ••••••••      ]    ☑ Keep in the keychain               │
│                                                                           │
│ 2  From ~/.ssh/config   [ jump-2                ▾ ]                  [✕]  │
│    ops@10.0.4.7, port 2222, key ~/.ssh/ops                                │
│                                                                           │
│ + Add another SSH server                                                  │
│                                                                           │
│ The database host is looked up by the last SSH server, not by this        │
│ computer. "localhost" is that server itself.                              │
└───────────────────────────────────────────────────────────────────────────┘
```

- [ ] The line with the arrows follows what is typed, and is one sentence for screen readers.
- [ ] **Sign in with:** *SSH agent* (default; shows how many keys it holds, or that no agent runs), *Key file*, *Password*, *Ask when connecting*.
- [ ] A host from `~/.ssh/config` shows what it stands for, and is read again at every connect. If it uses a line SaveSlot does not support, the form says so at once and **Save** still works:

```
│ 2  From ~/.ssh/config   [ legacy-dc             ▾ ]                  [✕]  │
│    ✕ Cannot be used: line 41 has "ProxyCommand", which SaveSlot does      │
│      not run. Enter the server by hand, or choose another route.          │
```

- [ ] The connection's details, the title bar's tooltip and Services name the route: *via bastion.acme.com, jump-2*.

### Testing step by step

**Test connection** names each step, so it is plain which one failed:

```
│ ✓ bastion.acme.com   signed in as deploy (agent key SHA256:pX9…)   41 ms  │
│ ✓ jump-2             signed in as ops (~/.ssh/ops)                 63 ms  │
│ ✕ db.internal:5432   jump-2 cannot reach this address                     │
│   Check the database's host and port as seen from jump-2, and that its    │
│   firewall lets jump-2 in.                                                │
```

### Questions

First visit to an SSH server. **Cancel** has the focus, as everywhere:

```
┌ Is this the right SSH server? ────────────────────────────────────────────┐
│ SaveSlot has not connected to bastion.acme.com before.                    │
│                                                                           │
│   ED25519   SHA256:uNiVztksCsDhcc0u9e8BrTXI2rXK3qUlTvZEbHXQ8bk            │
│                                                                           │
│ Compare this fingerprint with one from whoever runs the server.           │
│ SaveSlot remembers it and refuses the server if it ever changes.          │
│                                                   [Cancel]  [Trust]       │
└───────────────────────────────────────────────────────────────────────────┘
```

A key that changed. There is nothing to press that connects anyway:

```
┌ The SSH server's key has changed ─────────────────────────────────────────┐
│ ✕ bastion.acme.com is not showing the key it had before. Someone may be   │
│   between you and the server, or the server was set up again.             │
│                                                                           │
│   Known   ED25519  SHA256:uNiVztksCsDhcc0u9e8BrTXI2rXK3qUlTvZEbHXQ8bk     │
│   Now     ED25519  SHA256:9aTqWcYb2mJr0sLfVhK7dPzXeGn4uBi6oRtMvCy1QwE     │
│                                                                           │
│ If the change is expected, remove the old key: line 3 of SaveSlot's       │
│ known_hosts.                                                              │
│                                    [Open file location]  [Close]          │
└───────────────────────────────────────────────────────────────────────────┘
```

One-time code, with the server's own words shown as text and marked as the server's:

```
┌ bastion.acme.com asks ────────────────────────────────────────────────────┐
│ "Verification code:"                                                      │
│ [ ______ ]                                                                │
│ SaveSlot never keeps this.                       [Cancel]  [Continue]     │
└───────────────────────────────────────────────────────────────────────────┘
```

- [ ] A passphrase question has *Keep in the keychain*, off at first.
- [ ] Questions queue per data source. Two connects never show two dialogs at once.

### When the tunnel is lost

```
│ ✕ The SSH connection to bastion.acme.com was lost. Your 3 unapplied       │
│   changes are still here.                              [Reconnect]        │
```

- [ ] It uses the existing "Disconnected" state for every session of the data source, with the tunnel as the cause: one message, not one per tab.
- [ ] **Reconnect** opens the tunnel once and all sessions through it.
- [ ] A computer waking from sleep notices a dead tunnel at once and does not wait for the keep-alives.

## Shared and imported connections

- [ ] **Workspaces:** hops are saved in `workspace.toml` without secrets. A path to a key is written only when it is under the home folder, as `~/…`, because another path does not travel. The form suggests an alias from `~/.ssh/config` for shared data sources, where each person has their own user and key.
- [ ] **A workspace from someone else** must not send a key or password anywhere by itself. The first connect of a data source that came with a workspace shows the route, tunnel included, before it signs in to anything.
- [ ] **Import from other tools:** tunnels of DBeaver, DataGrip and Beekeeper Studio are read into hops, never their passwords or passphrases. Such a connection is ticked like any other when everything about the tunnel was understood. Otherwise it stays unticked and says why. This amends ADR-102, decision 4.
- [ ] **Copy connection string** leaves the tunnel out and says so.
- [ ] **Command line and run configurations** need no change: they name a data source.
- [ ] The settings archive (Phase 17k) carries hops like the rest of a connection, and never SaveSlot's `known_hosts`: trust is not copied between computers.

## Tests

- UI tests with a stand-in tunnel: every question, its Cancel, two connects at once, each failed step in **Test connection**, a lost tunnel with unapplied edits.
- Importer fixtures of the three tools with one hop, two hops, an unknown handler and an encrypted password.
- Keyboard only: set up two hops, answer each question, reorder and remove a hop.
- Two-computer workspace test: a data source with an alias connects on a second configuration with another user.
- By hand, on each system: an agent key, a hardware key through the agent, Pageant on Windows.

## Acceptance

A new user connects through a host of their `~/.ssh/config` with three choices: route, host, **Test connection**. Every failed step names the server it failed at and what to do.

## Docs

`docs/user/ssh-tunnels.md`; `docs/user/connections.md` (Route, imports); `docs/user/workspaces.md`; CHANGELOG.
