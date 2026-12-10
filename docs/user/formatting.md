# Formatting SQL

SaveSlot's formatter lays queries out clause by clause and breaks long lists one item per line. It only changes whitespace and the case of words: tokens and comments are never added, removed or reordered. (The editor command arrives with the editor integration; the formatter itself is ready.)

## What it does

- `SELECT`, `FROM`, `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY`, `LIMIT` and the clauses of `INSERT`, `UPDATE` and `DELETE` start on their own lines.
- A clause stays on one line when it fits the maximum line width; otherwise its items go one per line, indented.
- Long `AND` / `OR` chains, `CASE` expressions, subqueries and `JOIN`s break the same way.
- `CREATE TABLE` puts each column and constraint on its own line.
- Comments stay where they are: a comment after code stays after it, a comment on its own line stays on its own line.
- Statements SaveSlot does not understand, psql lines (`\set`), dollar-quoted bodies and text with syntax errors are left exactly as written. The rest of the file is still formatted.
- As a last check, each statement is compared with the original: if formatting would have changed anything but whitespace and word case, that statement is left as written.

Format the whole file, or a selection: the selection grows to whole statements.

## Settings

Settings live in `code-style.toml`. Missing keys keep their defaults; a misspelled key or a wrong value is reported instead of being ignored.

| Key | Default | Values |
|---|---|---|
| `keyword_case` | `upper` | `upper`, `lower`, `preserve` |
| `identifier_case` | `preserve` | `lower`, `upper`, `preserve` (unquoted names only; `"Quoted"` names never change) |
| `function_case` | `lower` | `upper`, `lower`, `preserve` |
| `indent_size` | `4` | 1 to 16 |
| `comma_position` | `trailing` | `trailing`, `leading` (between the items of a clause; lists in parentheses always end lines with the comma) |
| `boolean_operator_position` | `leading` | `leading`, `trailing` (`AND` / `OR`) |
| `max_line_width` | `100` | 40 to 400 |
| `align_aliases` | `false` | pads select items so the aliases line up (one item per line) |
| `align_set_equals` | `false` | pads `SET` columns so the `=` signs line up (one item per line) |
| `blank_lines_between_statements` | `1` | 0 to 3 |

Wrap rules are in a `[wrap]` table: `select_list`, `where`, `join` and `values`, each `always`, `auto` (the default: break only when it does not fit) or `never`.

```toml
keyword_case = "lower"
comma_position = "leading"

[wrap]
select_list = "always"
```

Changing a default changes how existing users' files are formatted, so the defaults above are stable.
