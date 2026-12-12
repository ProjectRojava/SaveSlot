# ADR-055: The status bar's round trip is measured on connect, reconnect and click, never on a timer

- **Status:** Accepted (status bar redesign, v0.6).

## Context

The redesigned status bar shows the connection's health as a coloured dot with the round trip to the server (*38 ms*). A live figure would need traffic on a schedule. SaveSlot already chose to send nothing to an idle server by default: the session keepalive (`keepalive_secs`) is opt-in. Unrequested traffic has real costs:

- a serverless CockroachDB cluster (CockroachDB Cloud Basic) cannot scale down while it receives statements, and every statement uses request units the user pays for;
- a server's idle limits (`idle_session_timeout`, a proxy's idle timeout) are reset, which hides the behaviour the user configured;
- a periodic ping can make it look as if the user was active.

## Decision

1. The round trip is measured with the driver's `ping` (an empty simple-query statement, which touches no data and opens no transaction) on the primary session only.
2. It is measured when the workspace connects, after a reconnect, and when the user clicks the indicator. There is no timer.
3. It is skipped while the primary session is busy (the reply would time the queue, not the network), while the connection is lost or reconnecting, and for local files (no `NETWORK` capability).
4. A failed measurement clears the figure; losing the connection clears it too. Losing the connection is detected by the session's state watch, as before, not by the ping.
5. The tooltip says when the figure was taken and that SaveSlot sends nothing to an idle server on its own.

## Consequences

- The figure can be old. The tooltip says so, and a click refreshes it.
- An idle connection stays idle: serverless clusters can scale down and idle limits behave as configured.
- Users who want regular traffic still turn on the keepalive. It does not update the figure, because it runs inside the driver and reports nothing.
