# ADR-056: The status bar shows SaveSlot's own memory and CPU, read with `sysinfo` for this process only

- **Status:** Accepted (status bar, v0.6).

## Context

Users asked for memory and CPU figures in the status bar. Three questions were open: whose use to show, how to read it on Linux, macOS and Windows, and what it may cost.

- **Whose use.** The database server's use cannot be read the same way on every engine. PostgreSQL has no SQL view of its host's CPU or memory, CockroachDB reports node metrics only to some roles, and SQLite runs inside SaveSlot. Figures that appear on one engine and not on another, or need extra privileges, would mislead. SaveSlot's own process can always be measured, and it is what a user can act on (close a large result, cancel an import).
- **How to read it.** Reading process CPU time and resident memory needs a platform API per OS (`getrusage` or `/proc`, `task_info`, `GetProcessTimes` / `GetProcessMemoryInfo`). Calling them directly means `unsafe` FFI in three versions. `sysinfo` wraps them and is already in the dependency graph (0.31.4, through `zed-scap` on some platforms).
- **Which version.** `sysinfo` 0.31 computes a process's CPU use on Linux only when every process on the machine is refreshed, which means reading all of `/proc` on every sample. From 0.32 on, refreshing one process computes its CPU use too.

## Decision

1. Show SaveSlot's own resident memory and its share of the machine's CPU (0–100 %: one busy core of eight is 12.5 %). The tooltip says the database server is not included.
2. Depend on `sysinfo` `=0.40.5` in `saveslot-app` only, with `default-features = false, features = ["system"]`. That leaves out the rayon thread pool and the disk, network, component, user and GPU readers. The version is pinned because its API changes between minor versions.
3. Read this process only (`ProcessesToUpdate::Some(&[own pid])`), never the process list.
4. One app-wide `ResourceMonitor` samples every 2 seconds on the background executor. The reads are system calls and stay off the main thread. It renders itself as the status bar item and notifies only when the figures change. GPUI redraws the views that contain a notified view, so a changed sample redraws the window, at most once every 2 seconds.
5. If the platform refuses (`System::new` or the current pid fails), the item is not shown. Nothing panics.

## Consequences

- Where `zed-scap` is built, two `sysinfo` versions are compiled. The cost is build time only. The `system`-only feature set keeps the new one small; it adds `objc2-io-kit` on macOS.
- The first CPU figure after start is 0 %: CPU use is a difference between two reads.
- Showing the server's own figures later would need a capability and engine-specific queries. Such figures belong to the server, not in this item.
