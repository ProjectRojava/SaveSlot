# Phase 22f: Live overview

| | |
|---|---|
| **Status** | Draft, for later (see the [parent](phase-22-real-servers.md)) |
| **Parent** | [Phase 22](phase-22-real-servers.md) |
| **Depends on** | 22e |
| **Unblocks** | 22g |
| **Size** | M |
| **Feature IDs** | AD-8 (screen) |

## Goal

One screen answers "is this server all right, and if not, since when?", and one click leads to the reason.

## Opening it

- The first entry of **Database objects**, above Activity, on servers that have figures.
- **Search everywhere** → *Server overview*. It gets an action of its own (`OpenServerOverview`) without a shortcut at first.
- It never opens by itself.

## Screens

### Running

```
┌ Overview · prod-db ───────────────────────────────────────────────────────┐
│ ● Live, every [10 s ▾]   Last [30 min ▾]            [Pause]  [Refresh]    │
│ PostgreSQL 18.1 · up 41 days · primary, 2 replicas                        │
├─────────────────────────────────────┬─────────────────────────────────────┤
│ Connections                84 / 200 │ Transactions per second       1,240 │
│                             ▁▂▃▅▆▇  │  ▃▃▄▃▅▄▃▄▃▄▅▃▄▄▃▄▃▃▄▅▄▃▄▃▄▄▃▄▃▄     │
│  ▁▁▂▂▂▂▃▂▂▂▃▃▂▂▂▃▃▃▄▄▅▅▅▆▆▇         │                                     │
├─────────────────────────────────────┼─────────────────────────────────────┤
│ ▲ Waiting for a lock              6 │ ▲ Longest running statement   6 min │
│  ▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▂▃▅▇          │  ▁▁▁▂▁▁▁▁▂▁▁▁▁▁▁▁▁▁▁▂▃▄▅▆▇          │
│                       Show locks ▸  │                    Show activity ▸  │
├─────────────────────────────────────┼─────────────────────────────────────┤
│ Reads served from memory     99.2 % │ Behind the primary                  │
│  ▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇        │  replica-1   0.2 s                  │
│                                     │  replica-2   1.1 s                  │
├─────────────────────────────────────┴─────────────────────────────────────┤
│ Rolled back 0.4 %   Deadlocks 0   Temporary files 0 B/s   Size 212 GB     │
└───────────────────────────────────────────────────────────────────────────┘
```

- [ ] Two columns, one in a narrow window. A figure the server does not have leaves no empty tile.
- [ ] **▲ and a word mark what needs attention** (22e's rules), with the reason in the tooltip: "6 sessions have waited for a lock for more than 30 s". Colour is never the only sign.
- [ ] A gap in the readings is a gap in the line.
- [ ] Every axis starts at zero, except shares, which run from 0 to 100 %.
- [ ] Hovering shows the time and value on **all** charts at once, so that causes can be compared.

### One figure

Click a tile, or press Enter on it:

```
┌ Overview · prod-db ▸ Connections ─────────────────────────────────────────┐
│ [‹ All figures]   Last [ 6 hours ▾]                 [Copy]  [Export…]     │
├───────────────────────────────────────────────────────────────────────────┤
│ 200 ┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄ most allowed         │
│                                                                           │
│ 100                                               ▁▂▃▅▆▇                  │
│     ▂▂▃▂▂▃▂▂▃▃▂▂▃▂▂▃                 ▂▂▃▂▂▃▃▄▄▅▅▆▇                        │
│   0 ────────────────────┤ not read ├──────────────────────────────────    │
│     09:00        10:00        11:00        12:00        13:00             │
├───────────────────────────────────────────────────────────────────────────┤
│ Now 84   Lowest 21   Average 38   Highest 91 at 13:42                     │
│ Open sessions of every database on this server, 3 of them SaveSlot's.     │
│                                                         Show activity ▸   │
└───────────────────────────────────────────────────────────────────────────┘
```

- [ ] 30 minutes, 1 hour, 6 hours, 24 hours, 7 days. Drag to zoom, double-click to go back, as in result charts.
- [ ] One line says what the figure is and where it comes from.
- [ ] **Export** gives PNG, SVG or CSV. **Copy** gives the values.
- [ ] Reuses `ChartLayout` of `saveslot-core::chart` for axes, zoom and export. A tile's small chart is a new, simpler painter.

### Where each figure leads

| Figure | Opens |
|---|---|
| Connections, Running statements, Longest running statement | Activity |
| Waiting for a lock | Locks |
| Throughput, Reads served from memory, Temporary files | Top statements |
| Connections near the limit | Activity, and `max_connections` in Server settings from the tooltip |

They open beside the overview, which goes on reading.

### Not everything is visible

```
│ ⓘ Your role sees only its own sessions. Two figures are incomplete.       │
│   Ask for pg_read_all_stats to see them all.                              │
├─────────────────────────────────────┬─────────────────────────────────────┤
│ Running statements       at least 1 │ Longest running statement           │
│  incomplete                         │  not visible to your role           │
```

### Paused and stopped

```
│ ❚❚ Paused: nobody used SaveSlot for 30 minutes.               [Resume]    │
```
```
│ ❚❚ Not reading yet. This database pauses when idle, and reading it every  │
│    10 seconds keeps it awake, which may cost money.            [Start]    │
```
```
│ ⚠ Reading every 60 s: the server took more than 1 s to answer.            │
```
```
│ ✕ Stopped after 3 failed reads: connection refused.         [Try again]   │
```

### First opening

Tiles show *Reading…*, then their value. A rate needs two readings and says *in 10 s* until then. The chart starts with what was kept from the last days.

## Work

- [ ] `AdminView::Overview` with its own tab type. `AdminTab` is built around one table and a filter, so it is not stretched to fit.
- [ ] The tiles draw from 22e's `Series`. Layout happens when a sample arrives, never in `render`.
- [ ] The open overview, its span and its pace come back when a session is restored, **paused**: opening SaveSlot must not start reading ten servers.
- [ ] **For screen readers** each tile is one line: "Connections, 84 of 200, rising". The detail view offers its values as a table.
- [ ] Keyboard: arrow keys between tiles, Enter for the figure, `Esc` back, `F5` to read now.
- [ ] *Reduce motion* updates the charts without movement.
- [ ] Every text is in the language file; numbers and times follow the app's existing format.
- [ ] Status bar: while an overview reads, the connection's tooltip says so. The sentence "nothing is sent on a timer" gets its exception, there and in the user guide.

## Tests

- UI tests with a stand-in sampler: each state above, one and two columns, attention on and off, every link, restore after a restart.
- A picture test of tiles and detail chart in the light, dark and high-contrast themes.
- Speed: 20 tiles updating every 5 s take under 2 % of one core; moving the pointer across the detail chart stays at 60 fps.
- By hand in a real window: keyboard only, and a screen reader on each system.

## Acceptance

With a held lock and a slow statement on a test server, someone who has never seen the screen finds the blocking session in two clicks from the overview, on all four databases. (On CockroachDB, only if S34 found a source for lock waits. Otherwise from the longest running statement.)

## Not in this version

Arranging or hiding tiles, own figures from a query, comparing two servers in one chart. Each can be added without changing what is stored.

## Docs

`docs/user/server-overview.md` (what each figure means, on each database, and what it costs), `docs/user/administration.md`, `docs/user/interface.md`, CHANGELOG.
