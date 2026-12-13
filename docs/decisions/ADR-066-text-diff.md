# ADR-066: Text differences are computed in `saveslot-core` and drawn by `DiffView`

- **Status:** Accepted (Phase 14m). Extends ADR-045.

## Decision

1. **`saveslot_core::text_diff`** diffs lines, then words within lines that replace one another, and returns for each line the runs to draw: syntax class and whether changed. Every range is on a character boundary.
2. **`similar` (pinned `=2.7.0`)**, already in the build through GPUI Kit, does the diffing, with a two-second deadline after which the result is coarser rather than late. Lines over 4,000 bytes are not compared word by word.
3. **Words** are runs of letters, digits and `_`, runs of white space, and single other characters.
4. **Highlighting** comes from our SQL lexer over the whole text, so strings and comments that span lines are coloured on every line.
5. **Navigation steps by hunk**, a run of differing lines. Cell comparisons still step by row.
6. **Callers compute the diff off the UI thread** and hand the view the result.
