//! The user page for inspections, generated from the registry so it cannot go stale.

use super::{Inspection, registry};
use crate::Severity;

fn level(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::WeakWarning => "weak warning",
    }
}

fn engines(i: &dyn Inspection) -> String {
    use saveslot_sql::Dialect::*;
    let names: Vec<&str> = [
        (Postgres, "PostgreSQL"),
        (CockroachDb, "CockroachDB"),
        (Sqlite, "SQLite"),
        (MySql(Default::default()), "MySQL, MariaDB"),
    ]
    .into_iter()
    .filter(|(d, _)| i.applies_to(*d))
    .map(|(_, n)| n)
    .collect();
    if names.len() == 4 {
        "all engines".into()
    } else {
        names.join(", ")
    }
}

/// `docs/user/inspections.md`. A test compares it with the committed file.
pub fn user_docs() -> String {
    let mut out = String::from(
        "<!-- Generated from the inspection registry by `saveslot-lang`; do not edit. Run `UPDATE_DOCS=1 cargo test -p saveslot-lang the_shipped_page` to regenerate. -->\n\n\
# Inspections\n\n\
Inspections find mistakes that the server would accept (or that it would reject late) while you type: a `DELETE` with no `WHERE`, a comparison with `NULL`, a `NOT IN` over a column that can be empty. They show as underlines in the editor and in the **Problems** tab, and many have a fix on `Alt+Enter`.\n\n\
An inspection says nothing next to a syntax error, and nothing about a name or type SaveSlot has not loaded yet.\n\n\
## Changing how loud an inspection is\n\n\
Inspections are set in `inspections.toml` in the configuration folder (**Settings → Open config folder**):\n\n\
```toml\n[inspections]\nnull-comparison = \"error\"\nunused-alias = \"off\"\n```\n\n\
Each value is `error`, `warning`, `weak-warning` or `off`. An unknown name or value is reported in the console's **Output** and ignored; the rest of the file still applies.\n\n\
## Turning one off for a statement or a file\n\n\
Put a comment directly in front of the statement:\n\n\
```sql\n-- saveslot:ignore delete-without-where\nDELETE FROM scratch;\n```\n\n\
Several names are separated by commas. `-- saveslot:ignore-file <name>` hides an inspection in the whole script. A suppression that hides nothing is itself reported as a weak warning (`unused-suppression`), so stale ones do not pile up.\n\n\
## The inspections\n\n",
    );
    out.push_str("| Name | Default | Engines |\n|---|---|---|\n");
    for i in registry() {
        let default = if i.default_enabled() {
            level(i.default_severity()).to_owned()
        } else {
            "off".to_owned()
        };
        out.push_str(&format!(
            "| [`{}`](#{}) | {default} | {} |\n",
            i.id(),
            i.id(),
            engines(*i)
        ));
    }
    for i in registry() {
        out.push_str(&format!(
            "\n<a id=\"{}\"></a>\n\n### {}\n\n**`{}`**. {}\n\n{}\n",
            i.id(),
            i.title(),
            i.id(),
            match i.default_enabled() {
                true => format!("Default: {}.", level(i.default_severity())),
                false => format!(
                    "Off by default; {} when turned on.",
                    level(i.default_severity())
                ),
            },
            i.description()
        ));
        if let Some(example) = i.positives().first() {
            out.push_str(&format!("\n```sql\n{example}\n```\n"));
        }
    }
    out.push_str("\n### `unused-suppression`\n\nA `saveslot:ignore` comment that hides nothing, or that names something that is not an inspection. Weak warning; it cannot be turned off, because it only ever reports your own comments.\n");
    out
}
