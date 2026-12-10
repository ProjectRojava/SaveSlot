# Phase 11g: Completion engine

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (ED-2–ED-4, ranking, ED-5 data) |
| **Depends on** | 11e |
| **Unblocks** | 11k (popup wiring) |
| **Size** | L |

## Goal

A pure `completions(analysis, offset) -> Vec<CompletionItem>` that is fast enough for typing, with FK-based join completion. The popup itself is wired in 11k.

## Work

- [x] Position detection on the CST (including error-recovered trees): clause context, qualifier (`u.`), inside call, inside `INSERT` column list or `VALUES`.
- [x] Items: position-aware keywords; objects with schema qualification when not on `search_path`; columns of tables in scope (alias-prefixed when ambiguous); CTE columns; functions with signature detail; `*` expansion item.
- [x] `INSERT INTO t (` column list and matching `VALUES (` placeholders; `GROUP BY` completion of non-aggregated select items.
- [x] Join completion: after `ON`, conditions from FKs (`c.id = o.customer_id`); after `JOIN`, whole clauses (`customers c ON c.id = o.customer_id`).
- [x] Ranking: scope locality > type compatibility > usage frequency (from history, local only) > alphabetical.
- [x] Parameter info: signature and active argument while inside a call; column-name inlay hints for `INSERT … VALUES` rows (data only; rendering in 11k).
- [x] `CompletionItem` carries kind/icon, label, detail, documentation payload, insert text and edit range.

## Tests

- Snapshot of the top 10 items at `$0`-marked caret fixtures, including mid-edit (broken) statements.
- Property: never panics at any offset of any fixture.
- Latency test against the 10k-table fixture (hard gate in 11m).

## Acceptance

1. Criterion 1: `SELECT | FROM orders o JOIN customers c ON |` offers `o.*`/`c.*` columns and the FK join condition, p95 under 50 ms on the 10k-table fixture.
2. Criterion 2 (completion part): `SELECT u. FROM users u` completes `u.` columns.
