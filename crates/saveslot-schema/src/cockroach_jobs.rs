//! CockroachDB `BACKUP`, `RESTORE`, `EXPORT` and `IMPORT INTO` statements (Phase 15r, ADR-077),
//! and the masking of the credentials typed into destinations. Every builder returns the text to
//! run and the text to show: they differ only where a secret was, which `shown` replaces with
//! `***`. Nothing but `shown` may reach a preview, the history or a log.

use saveslot_core::{quote_literal, sql::quote_ident};
use saveslot_lang::is_secret_name;

/// What a backup or restore covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Cluster,
    Database(String),
    Table { schema: String, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Built {
    pub run: String,
    pub shown: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn refuse<T>(m: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(m.into()))
}

fn ident(n: &str) -> Result<String, Refusal> {
    quote_ident(n).map_err(|e| Refusal(e.to_string()))
}

const MASK: &str = "***";

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(h) = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(if b[i] == b'+' { b' ' } else { b[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A parameter whose value is a secret (or the id half of a key pair: masking too much is safe).
fn secret_param(name: &str) -> bool {
    let n = percent_decode(name).to_ascii_lowercase();
    is_secret_name(&n)
        || n.contains("account_key")
        || n.contains("access_key")
        || n.ends_with("key")
        || n.contains("sas")
        || n.contains("auth_token")
}

/// `uri` with every credential replaced: the password of `user:password@host`, and the value of
/// each query parameter named like a secret (also when its name is percent-encoded).
pub fn mask_uri(uri: &str) -> String {
    let (base, query) = match uri.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (uri, None),
    };
    let mut base = base.to_owned();
    if let Some((scheme, rest)) = base.split_once("://") {
        // A password may hold characters a URI should have encoded: the last `@` ends the userinfo.
        if let Some((userinfo, after)) = rest.rsplit_once('@') {
            let masked = match userinfo.split_once(':') {
                Some((user, _)) => format!("{user}:{MASK}"),
                None => userinfo.to_owned(),
            };
            base = format!("{scheme}://{masked}@{after}");
        }
    }
    match query {
        None => base,
        Some(q) => {
            let masked: Vec<String> = q
                .split('&')
                .map(|p| match p.split_once('=') {
                    Some((k, _)) if secret_param(k) => format!("{k}={MASK}"),
                    _ => p.to_owned(),
                })
                .collect();
            format!("{base}?{}", masked.join("&"))
        }
    }
}

/// `text` (a statement, a log line, an error message) with every destination URI masked and
/// every `encryption_passphrase = '…'` replaced.
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let start = rest[..at]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.'))
            .map_or(0, |i| {
                i + rest[i..].chars().next().map_or(1, char::len_utf8)
            });
        let end = rest[at..]
            .find(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | ')' | ','))
            .map_or(rest.len(), |e| at + e);
        out.push_str(&rest[..start]);
        out.push_str(&mask_uri(&rest[start..end]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    mask_passphrases(&out)
}

fn mask_passphrases(text: &str) -> String {
    const KEY: &str = "encryption_passphrase";
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(i) = lower[from..].find(KEY) {
        let after_key = from + i + KEY.len();
        out.push_str(&text[from..after_key]);
        from = after_key;
        // `= '<literal>'`, the literal ending at the first quote that is not doubled.
        let rest = &text[after_key..];
        let Some(eq) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(lit) = eq.trim_start().strip_prefix('\'') else {
            continue;
        };
        let mut end = None;
        let mut chars = lit.char_indices().peekable();
        while let Some((j, c)) = chars.next() {
            if c == '\'' {
                if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                    chars.next();
                } else {
                    end = Some(j + 1);
                    break;
                }
            }
        }
        // An unterminated literal is masked to the end of the text.
        let consumed = rest.len() - lit.len() + end.unwrap_or(lit.len());
        out.push_str(" = '***'");
        from = after_key + consumed;
    }
    out.push_str(&text[from..]);
    out
}

#[derive(Clone, Copy)]
enum Mode {
    Run,
    Shown,
}

fn uri_lit(uri: &str, m: Mode) -> String {
    quote_literal(&match m {
        Mode::Run => uri.to_owned(),
        Mode::Shown => mask_uri(uri),
    })
}

fn pass_lit(p: &str, m: Mode) -> String {
    match m {
        Mode::Run => quote_literal(p),
        Mode::Shown => format!("'{MASK}'"),
    }
}

fn check_uri(uri: &str) -> Result<(), Refusal> {
    if uri.trim().is_empty() || !uri.contains("://") {
        return refuse("Enter a destination such as nodelocal://1/backups or s3://bucket/path.");
    }
    Ok(())
}

fn scope_text(s: &Scope) -> Result<String, Refusal> {
    Ok(match s {
        Scope::Cluster => String::new(),
        Scope::Database(d) => format!(" DATABASE {}", ident(d)?),
        Scope::Table { schema, name } => format!(" TABLE {}.{}", ident(schema)?, ident(name)?),
    })
}

#[derive(Debug, Clone, Default)]
pub struct BackupOptions {
    pub uri: String,
    /// `AS OF SYSTEM TIME`, e.g. `-10s`.
    pub as_of: Option<String>,
    pub revision_history: bool,
    /// Add to the latest backup of an existing collection.
    pub incremental: bool,
    pub passphrase: Option<String>,
    /// A KMS key URI (`aws-kms://…`, `gs:///…`) to encrypt with instead of a passphrase.
    pub kms: Option<String>,
}

/// `BACKUP … INTO …`, always `DETACHED`: the statement returns the job id at once and the jobs
/// tab shows the progress.
pub fn backup(scope: &Scope, o: &BackupOptions) -> Result<Built, Refusal> {
    check_uri(&o.uri)?;
    let build = |m| -> Result<String, Refusal> {
        let target = if o.incremental {
            "INTO LATEST IN"
        } else {
            "INTO"
        };
        let mut s = format!(
            "BACKUP{} {target} {}",
            scope_text(scope)?,
            uri_lit(&o.uri, m)
        );
        if let Some(t) = o.as_of.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            s.push_str(&format!(" AS OF SYSTEM TIME {}", quote_literal(t)));
        }
        let mut with = vec!["detached".to_owned()];
        if o.revision_history {
            with.push("revision_history".into());
        }
        if let Some(p) = o.passphrase.as_deref().filter(|p| !p.is_empty()) {
            with.push(format!("encryption_passphrase = {}", pass_lit(p, m)));
        }
        if let Some(k) = o.kms.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            if o.passphrase.as_deref().is_some_and(|p| !p.is_empty()) {
                return refuse("Use a passphrase or a KMS key, not both.");
            }
            with.push(format!("kms = {}", uri_lit(k, m)));
        }
        s.push_str(&format!(" WITH {}", with.join(", ")));
        Ok(s)
    };
    Ok(Built {
        run: build(Mode::Run)?,
        shown: build(Mode::Shown)?,
    })
}

/// `SHOW BACKUPS IN <collection>`: the backups a restore can pick from. A read, so the dialog
/// runs `run` and never writes it anywhere; `shown` is for messages.
pub fn show_backups(uri: &str) -> Result<Built, Refusal> {
    check_uri(uri)?;
    Ok(Built {
        run: format!("SHOW BACKUPS IN {}", uri_lit(uri, Mode::Run)),
        shown: format!("SHOW BACKUPS IN {}", uri_lit(uri, Mode::Shown)),
    })
}

#[derive(Debug, Clone, Default)]
pub struct RestoreOptions {
    pub uri: String,
    /// A backup of the collection (`SHOW BACKUPS IN`); `None` is the latest.
    pub backup: Option<String>,
    pub new_db_name: Option<String>,
    pub skip_missing_foreign_keys: bool,
    pub passphrase: Option<String>,
    pub kms: Option<String>,
}

pub fn restore(scope: &Scope, o: &RestoreOptions) -> Result<Built, Refusal> {
    check_uri(&o.uri)?;
    if o.new_db_name.is_some() && !matches!(scope, Scope::Database(_)) {
        return refuse("A new database name applies when restoring a database.");
    }
    let build = |m| -> Result<String, Refusal> {
        let from = match o.backup.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => quote_literal(b),
            None => "LATEST".to_owned(),
        };
        let mut s = format!(
            "RESTORE{} FROM {from} IN {}",
            scope_text(scope)?,
            uri_lit(&o.uri, m)
        );
        let mut with = vec!["detached".to_owned()];
        if let Some(n) = o.new_db_name.as_deref().filter(|n| !n.is_empty()) {
            with.push(format!("new_db_name = {}", quote_literal(n)));
        }
        if o.skip_missing_foreign_keys {
            with.push("skip_missing_foreign_keys".into());
        }
        if let Some(p) = o.passphrase.as_deref().filter(|p| !p.is_empty()) {
            with.push(format!("encryption_passphrase = {}", pass_lit(p, m)));
        }
        if let Some(k) = o.kms.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            if o.passphrase.as_deref().is_some_and(|p| !p.is_empty()) {
                return refuse("Use a passphrase or a KMS key, not both.");
            }
            with.push(format!("kms = {}", uri_lit(k, m)));
        }
        s.push_str(&format!(" WITH {}", with.join(", ")));
        Ok(s)
    };
    Ok(Built {
        run: build(Mode::Run)?,
        shown: build(Mode::Shown)?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Parquet,
}

/// `EXPORT INTO <format> '<uri>' FROM TABLE …` (CockroachDB notes that `EXPORT` may be replaced
/// by changefeeds; it still works, S31). A query source is written as given by the user.
pub fn export(
    table: Option<(&str, &str)>,
    query: Option<&str>,
    format: ExportFormat,
    uri: &str,
) -> Result<Built, Refusal> {
    check_uri(uri)?;
    let from = match (table, query.map(str::trim).filter(|q| !q.is_empty())) {
        (Some((s, t)), None) => format!("TABLE {}.{}", ident(s)?, ident(t)?),
        (None, Some(q)) => q.trim_end_matches(';').to_owned(),
        _ => return refuse("Export a table or a query, not both."),
    };
    let f = if format == ExportFormat::Csv {
        "CSV"
    } else {
        "PARQUET"
    };
    let build = |m| format!("EXPORT INTO {f} {} FROM {from}", uri_lit(uri, m));
    Ok(Built {
        run: build(Mode::Run),
        shown: build(Mode::Shown),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Csv,
    Avro,
    Delimited,
}

/// `IMPORT INTO table (columns) <format> DATA (uris) WITH detached`. The table is offline while
/// the job runs.
pub fn import_into(
    table: (&str, &str),
    columns: &[String],
    format: ImportFormat,
    uris: &[String],
) -> Result<Built, Refusal> {
    if uris.is_empty() {
        return refuse("Enter at least one file to import.");
    }
    for u in uris {
        check_uri(u)?;
    }
    let cols = if columns.is_empty() {
        String::new()
    } else {
        format!(
            " ({})",
            columns
                .iter()
                .map(|c| ident(c))
                .collect::<Result<Vec<_>, _>>()?
                .join(", ")
        )
    };
    let f = match format {
        ImportFormat::Csv => "CSV",
        ImportFormat::Avro => "AVRO",
        ImportFormat::Delimited => "DELIMITED",
    };
    let head = format!(
        "IMPORT INTO {}.{}{cols} {f} DATA",
        ident(table.0)?,
        ident(table.1)?
    );
    let build = |m| {
        format!(
            "{head} ({}) WITH detached",
            uris.iter()
                .map(|u| uri_lit(u, m))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Ok(Built {
        run: build(Mode::Run),
        shown: build(Mode::Shown),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "sUp3r/s3cret+key";

    #[test]
    fn a_kms_key_is_masked_in_backup_and_restore_and_excludes_a_passphrase() {
        let kms = format!("aws-kms:///arn:key?AWS_SECRET_ACCESS_KEY={SECRET}&REGION=us");
        let b = backup(
            &Scope::Cluster,
            &BackupOptions {
                uri: "nodelocal://1/b".into(),
                kms: Some(kms.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            b.run.contains(SECRET) && !b.shown.contains(SECRET),
            "{}",
            b.shown
        );
        assert!(b.shown.contains("kms = "));
        let r = restore(
            &Scope::Cluster,
            &RestoreOptions {
                uri: "nodelocal://1/b".into(),
                kms: Some(kms.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!r.shown.contains(SECRET));
        let both = BackupOptions {
            uri: "nodelocal://1/b".into(),
            kms: Some(kms),
            passphrase: Some("p".into()),
            ..Default::default()
        };
        assert!(backup(&Scope::Cluster, &both).is_err());
    }

    #[test]
    fn show_backups_masks_the_destination_for_display_only() {
        let uri = format!("s3://b/p?AWS_SECRET_ACCESS_KEY={SECRET}");
        let b = show_backups(&uri).unwrap();
        assert!(b.run.starts_with("SHOW BACKUPS IN '") && b.run.contains(SECRET));
        assert!(!b.shown.contains(SECRET));
        assert!(show_backups("").is_err());
    }

    #[test]
    fn credentials_in_every_form_are_masked() {
        for uri in [
            format!(
                "s3://bucket/path?AWS_ACCESS_KEY_ID=AKIA1&AWS_SECRET_ACCESS_KEY={SECRET}&AUTH=specified"
            ),
            format!("s3://bucket/path?AWS_SESSION_TOKEN={SECRET}"),
            format!("gs://b/p?CREDENTIALS={SECRET}"),
            format!("azure-blob://c/p?AZURE_ACCOUNT_NAME=n&AZURE_ACCOUNT_KEY={SECRET}"),
            format!("nodelocal://1/p?my_Password={SECRET}"),
            format!("s3://b/p?AWS%5FSECRET%5FACCESS%5FKEY={SECRET}"),
            format!("http://user:{SECRET}@host/path"),
            format!("kms://aws:///arn?AWS_SECRET_ACCESS_KEY={SECRET}&REGION=us"),
        ] {
            let m = mask_uri(&uri);
            assert!(!m.contains(SECRET) && !m.contains("s3cret"), "{uri} -> {m}");
        }
        // What is not secret survives.
        let m = mask_uri("s3://bucket/path?AUTH=specified&REGION=eu");
        assert_eq!(m, "s3://bucket/path?AUTH=specified&REGION=eu");
        assert_eq!(mask_uri("http://user:pw@host/p"), "http://user:***@host/p");
        assert_eq!(mask_uri("nodelocal://1/plain"), "nodelocal://1/plain");
    }

    #[test]
    fn a_shown_statement_has_no_secret_and_a_run_statement_has_all_of_them() {
        let o = BackupOptions {
            uri: format!("s3://b/p?AWS_SECRET_ACCESS_KEY={SECRET}"),
            passphrase: Some("hunter2".into()),
            revision_history: true,
            as_of: Some("-10s".into()),
            ..Default::default()
        };
        let b = backup(
            &Scope::Table {
                schema: "public".into(),
                name: "t".into(),
            },
            &o,
        )
        .unwrap();
        assert!(b.run.contains(SECRET) && b.run.contains("hunter2"));
        assert!(
            !b.shown.contains(SECRET) && !b.shown.contains("hunter2"),
            "{}",
            b.shown
        );
        assert_eq!(
            b.shown,
            r#"BACKUP TABLE "public"."t" INTO 's3://b/p?AWS_SECRET_ACCESS_KEY=***' AS OF SYSTEM TIME '-10s' WITH detached, revision_history, encryption_passphrase = '***'"#
        );
        let r = restore(
            &Scope::Database("d".into()),
            &RestoreOptions {
                uri: o.uri.clone(),
                new_db_name: Some("d2".into()),
                passphrase: Some("hunter2".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!r.shown.contains("hunter2") && !r.shown.contains(SECRET));
        assert!(
            r.shown
                .starts_with(r#"RESTORE DATABASE "d" FROM LATEST IN 's3://"#),
            "{}",
            r.shown
        );
    }

    #[test]
    fn statements_for_each_job_kind() {
        let b = backup(
            &Scope::Cluster,
            &BackupOptions {
                uri: "nodelocal://1/x".into(),
                incremental: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            b.run,
            "BACKUP INTO LATEST IN 'nodelocal://1/x' WITH detached"
        );
        let r = restore(
            &Scope::Table {
                schema: "s".into(),
                name: "t".into(),
            },
            &RestoreOptions {
                uri: "nodelocal://1/x".into(),
                backup: Some("/2026/12/14-115024.79".into()),
                skip_missing_foreign_keys: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            r.run,
            r#"RESTORE TABLE "s"."t" FROM '/2026/12/14-115024.79' IN 'nodelocal://1/x' WITH detached, skip_missing_foreign_keys"#
        );
        assert!(
            restore(
                &Scope::Cluster,
                &RestoreOptions {
                    uri: "nodelocal://1/x".into(),
                    new_db_name: Some("n".into()),
                    ..Default::default()
                }
            )
            .is_err()
        );
        let e = export(
            Some(("public", "t")),
            None,
            ExportFormat::Parquet,
            "nodelocal://1/e",
        )
        .unwrap();
        assert_eq!(
            e.run,
            r#"EXPORT INTO PARQUET 'nodelocal://1/e' FROM TABLE "public"."t""#
        );
        let e = export(
            None,
            Some("SELECT 1;"),
            ExportFormat::Csv,
            "nodelocal://1/e",
        )
        .unwrap();
        assert_eq!(e.run, "EXPORT INTO CSV 'nodelocal://1/e' FROM SELECT 1");
        assert!(export(None, None, ExportFormat::Csv, "nodelocal://1/e").is_err());
        let i = import_into(
            ("public", "t"),
            &["id".into(), "v".into()],
            ImportFormat::Csv,
            &["nodelocal://1/e/a.csv".into()],
        )
        .unwrap();
        assert_eq!(
            i.run,
            r#"IMPORT INTO "public"."t" ("id", "v") CSV DATA ('nodelocal://1/e/a.csv') WITH detached"#
        );
        assert!(import_into(("p", "t"), &[], ImportFormat::Avro, &[]).is_err());
        assert!(
            backup(
                &Scope::Cluster,
                &BackupOptions {
                    uri: "not a uri".into(),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn scrub_removes_credentials_from_error_text_and_logs() {
        let text = format!(
            "failed: BACKUP INTO 's3://b/p?AWS_SECRET_ACCESS_KEY={SECRET}&REGION=eu' WITH encryption_passphrase = 'hun''ter2', detached: access denied"
        );
        let s = scrub(&text);
        assert!(
            !s.contains(SECRET) && !s.contains("hun") && !s.contains("ter2"),
            "{s}"
        );
        assert!(
            s.contains("REGION=eu") && s.contains("access denied") && s.contains("detached"),
            "{s}"
        );
        assert_eq!(scrub("nothing secret here"), "nothing secret here");
        assert_eq!(scrub("café://x ünï"), "café://x ünï");
    }
}
