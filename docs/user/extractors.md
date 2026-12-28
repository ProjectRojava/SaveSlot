# Extractors (template export formats)

An extractor is a small text template that turns rows into any text format you need: a PHP array, a Python list, a wiki table, test fixtures. Use one from **Export** and from **Copy as** in the grid, just like the built-in formats.

> The names and helpers described here are stable from v0.10: a template you write today keeps working. Later versions may add more.

## Where

- **Templates tab:** right-click a grid and choose **Edit templates…**, or run *Edit templates* from Find action (Ctrl/Cmd+Shift+A), or click **Edit templates…** in the Export dialog. The left side is the template, the right side a live preview over the first rows of the table or query result you opened it from (or sample data). Errors show under the template with the line; **Go to line** puts the cursor there.
- **Copy as:** right-click a selection in a table grid → **Copy with template: *name***. The selection is rendered and copied (up to 8 MB).
- **Export:** the Export dialog lists the templates under **Templates**; pick one instead of a format. The file gets the template's extension.

Templates are files named `<name>.jinja` in the `extractors` folder of the SaveSlot config folder (**Open folder** in the Templates tab shows it). You can also edit them with any editor; SaveSlot reads the folder again each time it shows a list. A file that cannot be read or has an error is marked in the Templates tab and left out of the lists. Files larger than 256 KB are refused.

SaveSlot ships five examples: Markdown (aligned), PHP array, Python list of dicts, COPY text format and Confluence table. Saving a template with an example's name replaces the example; deleting the file brings it back.

## Writing a template

Templates use [Jinja](https://jinja.palletsprojects.com/) syntax (through MiniJinja). A template defines up to three macros:

```jinja
{%- set extension = "py" -%}
{%- macro header() -%}
rows = [
{% endmacro -%}
{%- macro row(row) %}    { {%- for c in columns %}{{ c.name | json }}: {{ row[loop.index0] | json }}{% if not loop.last %}, {% endif %}{% endfor -%} },
{% endmacro -%}
{%- macro footer() -%}
]
{% endmacro -%}
```

- `row(row)` is required and is called once per row. Declare it as `row(row, row_index)` to also get the row's position (counting from 0).
- `header()` is called once before the first row and `footer()` once after the last; leave either out to write nothing there.
- `{% set extension = "…" %}` at the top level sets the file extension for exports (`txt` when not set).
- Everything outside the macros is ignored, so comments and settings can go there.

Output is written exactly as the macros produce it: mind Jinja's whitespace rules (`{%-` and `-%}` trim the white space next to a tag).

## Context

| Name | What it is |
|---|---|
| `columns` | A list of `{name, type, category, nullable}`. `type` is the database's type name, `category` one of `bool`, `integer`, `numeric`, `float`, `text`, `bytes`, `uuid`, `date`, `time`, `timestamp`, `interval`, `json`, `inet`, `geometry`, `array`, `range`, `other`. `nullable` is `none` (not known) for now. |
| `row` | The row's values in column order. Booleans, integers and floats are typed values; NULL is `none`; everything else is the text the server sent, including exact decimals (`numeric`), so no digit is lost. |
| `source` | `{kind, name, dialect}`: `kind` is `table`, `query` or `selection`; `dialect` is `PostgreSQL`, `CockroachDB`, `SQLite`, `MySQL` or `MariaDB`. |

`{{ value }}` writes booleans as `true`/`false` and `none` as nothing.

## Helpers

Each helper can be called as a function or used as a filter (`{{ v | json }}` is `{{ json(v) }}`).

| Helper | Result |
|---|---|
| `quote_ident(name)` | An identifier quoted for the source's dialect: `"Order Date"`, or `` `Order Date` `` on MySQL and MariaDB. |
| `quote_literal(v)` | An SQL literal for the source's dialect: `NULL`, `TRUE`/`FALSE`, numbers bare, text quoted (`'it''s'`). |
| `json(v)` | The value as JSON. |
| `csv_escape(v, delimiter=",")` | Quoted only when needed, as the CSV export writes it. |
| `xml_escape(v)` | `&`, `<`, `>` and `"` escaped; characters XML cannot hold are replaced. |
| `md_escape(v)` | Safe inside a Markdown table cell: pipes and backslashes escaped, line breaks as `<br>`. |
| `format_number(v, decimals, grouping)` | Rounded to `decimals` (half up, on the exact text) with optional thousands commas. Values that aren't numbers are returned unchanged. |
| `format_date(v, pattern)` | A date or timestamp in a `strftime` pattern such as `%d.%m.%Y`. Values that aren't dates are returned unchanged. |

All of Jinja's built-in filters and tests also work (`upper`, `replace`, `default`, `is none`, `is number`, …).

## Limits

Templates run in a sandbox:

- They cannot read or write files, use the network or the environment; `include`, `import` and `extends` are refused.
- Work is limited: a template that loops for too long stops with "did too much work" and names the line.
- One call of a macro may write at most 16 MB, and Copy as stops at 8 MB.

When a template fails during an export, the export stops and shows the template's name, line and the problem.
