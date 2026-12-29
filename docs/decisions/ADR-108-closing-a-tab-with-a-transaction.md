# ADR-108: Closing a tab with an open transaction

- **Status:** Accepted (v0.10). Replaces the dialog's default from ADR-008.

## Context

Closing a console with an open transaction asked what to do, with **Rollback** as the answer Enter gave, and **Commit and close** closed the tab once the session left the transaction or after 5 seconds. A commit the server refused (a deferred constraint, a failed transaction) also leaves the transaction, so the tab closed and the changes were gone without a word.

## Decision

1. The tab closes only after the server answers the `COMMIT` with the tag `COMMIT`. There is no time limit.
2. On anything else (an error, a `ROLLBACK` tag, a lost connection) the tab stays open and a notice says the commit was not confirmed. Nothing is retried (design: an ambiguous commit is never retried).
3. A failed transaction is not offered **Commit and close**: the server would answer it by rolling back.
4. **Cancel** has the focus, so Enter loses nothing.

## Consequences

- A commit that hangs keeps its tab; the usual Cancel stops it.
- The dialog builds its own footer, because the alert dialog's confirm button cannot be Cancel.
