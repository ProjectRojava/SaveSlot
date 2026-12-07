# Phase 11h: Diagnostics, semantic highlighting and navigation data

| | |
|---|---|
| **Parent** | [Phase 11](phase-11-language-engine.md) §11.4 (ED-1, ED-8, NAV-2, quick doc) |
| **Depends on** | 11e; ADR-023 from 11a |
| **Unblocks** | 11k |
| **Size** | M |

## Goal

The analysis outputs the editor needs for colour, squiggles and Ctrl+Click, as pure data. Rendering is wired in 11k.

## Work

- [ ] **Semantic tokens:** table, view, column, alias, CTE, function, parameter, keyword, unresolved, local object; stable token-type and modifier legend.
- [ ] **Diagnostics part 1:** syntax errors (from `ERROR` nodes, with expected-token hints), unresolved object, unresolved column, ambiguous column. Severity, range, message and code per diagnostic; messages follow the UI copy rules.
- [ ] No false positives on unknown types, `Local` objects, temp tables, or objects in schemas the model hasn't loaded yet (the model's load level decides "unknown" vs "unresolved").
- [ ] **Go to declaration:** alias/CTE → definition range in file; object → model `ObjectId` (explorer node or source tab); column → table column.
- [ ] Hover payload: resolved object plus the Phase 10 quick-doc input.
- [ ] Debounce contract: analysis requests are coalesced at 100 ms by the caller; results carry the text version so stale results are dropped.

## Tests

- 200-case diagnostics snapshot suite on the fixture schema (unresolved, ambiguous, valid, mid-edit).
- Token snapshots for scoping edge cases.
- Declaration-target tests for alias, CTE, table, column, quoted names.

## Acceptance

1. Criterion 5: the 200-case suite matches with no false positives.
2. Criterion 2 (diagnostics part): `SELECT u. FROM users u` reports exactly one syntax error.
3. Criterion 8, data side: table, alias and column targets resolve correctly.
