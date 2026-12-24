//! Test data (Phase 13j, GR-16): per-column generators suggested from a column's type and name,
//! and the row generator that fills a table with them while keeping its keys unique and its
//! foreign keys pointing at existing rows. Loading the rows is the import load path
//! (`saveslot-transfer::generate`); sampling the referenced keys and the current maximum of a
//! sequence column is the runner's, with the SQL from here.
//!
//! Generation is deterministic for a seed: the preview shows the first rows the load will write.
//! The names, words and places are built in (no dependency, ADR-054).

use std::collections::{HashMap, HashSet};

use crate::describe::{ColumnDef, ForeignKeyDef, Generated, TableDescription};
use crate::dialect::dialect_for;
use crate::value::{Scalar, TypeCategory};
use crate::{Cell, ColumnMeta, CoreError, EngineKind};

/// Referenced keys sampled per foreign key, at most.
pub const SAMPLE_KEYS: usize = 10_000;
/// Attempts at a row whose key is already taken before giving up.
const ATTEMPTS: usize = 50;

// ---- random numbers ---------------------------------------------------------------------------

/// SplitMix64: small, fast and the same on every platform, so a seed gives the same rows.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// In `[min, max]` (`min` when the range is empty).
    pub fn range(&mut self, min: i64, max: i64) -> i64 {
        if max <= min {
            return min;
        }
        let span = (max as i128 - min as i128 + 1) as u128;
        (min as i128 + (self.next_u64() as u128 % span) as i128) as i64
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get(self.next_u64() as usize % items.len())
    }
}

// ---- generators -------------------------------------------------------------------------------

/// A built-in source of realistic values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fake {
    FirstName,
    LastName,
    FullName,
    Username,
    Email,
    Phone,
    Street,
    City,
    Country,
    PostalCode,
    Company,
    Url,
    Words,
    Sentence,
    Uuid,
    Bool,
    Time,
    Interval,
    Json,
    Bytes,
    Ip,
    Cidr,
}

/// How a column is filled.
#[derive(Debug, Clone, PartialEq)]
pub enum Generator {
    /// Left out of the insert: the column's default, identity or generated value.
    Default,
    Null,
    /// `start`, `start + step`, …; `start: None` continues after the column's current maximum.
    Sequence {
        start: Option<i64>,
        step: i64,
    },
    Integer {
        min: i64,
        max: i64,
    },
    Decimal {
        min: f64,
        max: f64,
        scale: u32,
    },
    List(Vec<String>),
    /// `#` a digit, `?` a capital letter, `*` a letter or digit, `\` takes the next character as
    /// it is; anything else is copied.
    Pattern(String),
    Fake(Fake),
    /// Days since 1970-01-01, both ends included.
    Date {
        from: i64,
        to: i64,
    },
    Timestamp {
        from: i64,
        to: i64,
    },
    /// Part `part` of a key sampled from foreign key `key` (an index into the table's
    /// `foreign_keys`).
    ForeignKey {
        key: usize,
        part: usize,
    },
}

/// The generator choices a column offers, as the dialog lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GenKind {
    Default,
    Null,
    Sequence,
    Integer,
    Decimal,
    List,
    Pattern,
    Fake(Fake),
    Date,
    Timestamp,
    ForeignKey,
}

impl GenKind {
    pub const ALL: [GenKind; 32] = [
        GenKind::Default,
        GenKind::Null,
        GenKind::Sequence,
        GenKind::Integer,
        GenKind::Decimal,
        GenKind::List,
        GenKind::Pattern,
        GenKind::Date,
        GenKind::Timestamp,
        GenKind::ForeignKey,
        GenKind::Fake(Fake::FirstName),
        GenKind::Fake(Fake::LastName),
        GenKind::Fake(Fake::FullName),
        GenKind::Fake(Fake::Username),
        GenKind::Fake(Fake::Email),
        GenKind::Fake(Fake::Phone),
        GenKind::Fake(Fake::Street),
        GenKind::Fake(Fake::City),
        GenKind::Fake(Fake::Country),
        GenKind::Fake(Fake::PostalCode),
        GenKind::Fake(Fake::Company),
        GenKind::Fake(Fake::Url),
        GenKind::Fake(Fake::Words),
        GenKind::Fake(Fake::Sentence),
        GenKind::Fake(Fake::Uuid),
        GenKind::Fake(Fake::Bool),
        GenKind::Fake(Fake::Time),
        GenKind::Fake(Fake::Interval),
        GenKind::Fake(Fake::Json),
        GenKind::Fake(Fake::Bytes),
        GenKind::Fake(Fake::Ip),
        GenKind::Fake(Fake::Cidr),
    ];

    pub fn label(self) -> &'static str {
        match self {
            GenKind::Default => "Default value",
            GenKind::Null => "NULL",
            GenKind::Sequence => "Sequence",
            GenKind::Integer => "Random integer",
            GenKind::Decimal => "Random decimal",
            GenKind::List => "From a list",
            GenKind::Pattern => "Pattern",
            GenKind::Date => "Date",
            GenKind::Timestamp => "Date and time",
            GenKind::ForeignKey => "Existing referenced key",
            GenKind::Fake(f) => match f {
                Fake::FirstName => "First name",
                Fake::LastName => "Last name",
                Fake::FullName => "Full name",
                Fake::Username => "User name",
                Fake::Email => "Email",
                Fake::Phone => "Phone number",
                Fake::Street => "Street address",
                Fake::City => "City",
                Fake::Country => "Country",
                Fake::PostalCode => "Postal code",
                Fake::Company => "Company",
                Fake::Url => "URL",
                Fake::Words => "Words",
                Fake::Sentence => "Sentence",
                Fake::Uuid => "UUID",
                Fake::Bool => "True or false",
                Fake::Time => "Time of day",
                Fake::Interval => "Interval",
                Fake::Json => "JSON object",
                Fake::Bytes => "Bytes",
                Fake::Ip => "IP address",
                Fake::Cidr => "Network (CIDR)",
            },
        }
    }

    /// The parameter text a newly chosen kind starts with.
    pub fn default_params(self) -> &'static str {
        match self {
            GenKind::Integer => "0..1000",
            GenKind::Decimal => "0..1000, 2",
            GenKind::List => "red, green, blue",
            GenKind::Pattern => "???-####",
            GenKind::Date | GenKind::Timestamp => "2020-01-01..2026-12-31",
            _ => "",
        }
    }

    /// What the parameter text means, or `None` when the kind takes none.
    pub fn params_hint(self) -> Option<&'static str> {
        Some(match self {
            GenKind::Sequence => "start, step (empty start: after the current maximum)",
            GenKind::Integer => "min..max",
            GenKind::Decimal => "min..max, decimals",
            GenKind::List => "values, comma-separated",
            GenKind::Pattern => "# digit, ? letter, * letter or digit",
            GenKind::Date | GenKind::Timestamp => "YYYY-MM-DD..YYYY-MM-DD",
            _ => return None,
        })
    }
}

impl Generator {
    pub fn kind(&self) -> GenKind {
        match self {
            Generator::Default => GenKind::Default,
            Generator::Null => GenKind::Null,
            Generator::Sequence { .. } => GenKind::Sequence,
            Generator::Integer { .. } => GenKind::Integer,
            Generator::Decimal { .. } => GenKind::Decimal,
            Generator::List(_) => GenKind::List,
            Generator::Pattern(_) => GenKind::Pattern,
            Generator::Fake(f) => GenKind::Fake(*f),
            Generator::Date { .. } => GenKind::Date,
            Generator::Timestamp { .. } => GenKind::Timestamp,
            Generator::ForeignKey { .. } => GenKind::ForeignKey,
        }
    }

    /// The parameter text the dialog shows; [`Generator::parse`] reads it back.
    pub fn params(&self) -> String {
        match self {
            Generator::Sequence { start, step } => match (start, step) {
                (None, 1) => String::new(),
                (None, s) => format!(", {s}"),
                (Some(a), 1) => a.to_string(),
                (Some(a), s) => format!("{a}, {s}"),
            },
            Generator::Integer { min, max } => format!("{min}..{max}"),
            Generator::Decimal { min, max, scale } => format!("{min}..{max}, {scale}"),
            Generator::List(v) => v.join(", "),
            Generator::Pattern(p) => p.clone(),
            Generator::Date { from, to } | Generator::Timestamp { from, to } => {
                format!("{}..{}", date_text(*from), date_text(*to))
            }
            _ => String::new(),
        }
    }

    /// The generator of `kind` with parameters `params`. `ForeignKey` needs the column's place
    /// in a foreign key, so it is built by [`plan_table`] only.
    pub fn parse(kind: GenKind, params: &str) -> Result<Generator, CoreError> {
        let bad = |what: &str| CoreError::Invalid(format!("{} needs {what}", kind.label()));
        let p = params.trim();
        Ok(match kind {
            GenKind::Default => Generator::Default,
            GenKind::Null => Generator::Null,
            GenKind::Sequence => {
                let (a, s) = p.split_once(',').unwrap_or((p, ""));
                let start = match a.trim() {
                    "" => None,
                    t => Some(t.parse().map_err(|_| bad("a whole number to start at"))?),
                };
                let step = match s.trim() {
                    "" => 1,
                    t => t.parse().map_err(|_| bad("a whole number as step"))?,
                };
                if step == 0 {
                    return Err(bad("a step other than 0"));
                }
                Generator::Sequence { start, step }
            }
            GenKind::Integer => {
                let (min, max) = range(p).ok_or_else(|| bad("min..max"))?;
                let min: i64 = min.parse().map_err(|_| bad("whole numbers: min..max"))?;
                let max: i64 = max.parse().map_err(|_| bad("whole numbers: min..max"))?;
                if max < min {
                    return Err(bad("min no larger than max"));
                }
                Generator::Integer { min, max }
            }
            GenKind::Decimal => {
                let (r, scale) = p.split_once(',').unwrap_or((p, "2"));
                let (min, max) = range(r).ok_or_else(|| bad("min..max, decimals"))?;
                let min: f64 = min.parse().map_err(|_| bad("numbers: min..max"))?;
                let max: f64 = max.parse().map_err(|_| bad("numbers: min..max"))?;
                let scale: u32 = scale
                    .trim()
                    .parse()
                    .ok()
                    .filter(|s| *s <= 12)
                    .ok_or_else(|| bad("0 to 12 decimals"))?;
                if !(min.is_finite() && max.is_finite()) || max < min {
                    return Err(bad("min no larger than max"));
                }
                Generator::Decimal { min, max, scale }
            }
            GenKind::List => {
                let v: Vec<String> = p
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                if v.is_empty() {
                    return Err(bad("at least one value"));
                }
                Generator::List(v)
            }
            GenKind::Pattern => {
                if p.is_empty() {
                    return Err(bad("a pattern"));
                }
                Generator::Pattern(p.to_owned())
            }
            GenKind::Date | GenKind::Timestamp => {
                let (a, b) = range(p).ok_or_else(|| bad("YYYY-MM-DD..YYYY-MM-DD"))?;
                let from = parse_date(a).ok_or_else(|| bad("dates as YYYY-MM-DD"))?;
                let to = parse_date(b).ok_or_else(|| bad("dates as YYYY-MM-DD"))?;
                if to < from {
                    return Err(bad("the first date no later than the second"));
                }
                if kind == GenKind::Date {
                    Generator::Date { from, to }
                } else {
                    Generator::Timestamp { from, to }
                }
            }
            GenKind::Fake(f) => Generator::Fake(f),
            GenKind::ForeignKey => {
                return Err(CoreError::Invalid(
                    "only a foreign-key column can take existing referenced keys".into(),
                ));
            }
        })
    }
}

fn range(p: &str) -> Option<(&str, &str)> {
    let (a, b) = p.split_once("..")?;
    Some((a.trim(), b.trim()))
}

// ---- dates ------------------------------------------------------------------------------------

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.trim().splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let days = days_from_civil(y, m, d);
    // Rejects 31 April and 29 February outside leap years.
    (civil_from_days(days) == (y, m, d)).then_some(days)
}

fn date_text(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

// ---- plans ------------------------------------------------------------------------------------

/// How one column is filled.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnPlan {
    pub name: String,
    pub type_name: String,
    pub scalar: Scalar,
    pub nullable: bool,
    /// The column has a default, identity or generated value, so it may be left out.
    pub has_default: bool,
    /// Longest text the column takes (`varchar(n)`, `char(n)`).
    pub max_len: Option<usize>,
    pub generator: Generator,
    /// Share of rows that get NULL, from 0 to 1.
    pub null_ratio: f64,
    /// Each value differs from the others of the run (text values get a run-unique suffix).
    pub unique: bool,
}

/// How one table is filled.
#[derive(Debug, Clone, PartialEq)]
pub struct TablePlan {
    pub schema: String,
    pub table: String,
    pub columns: Vec<ColumnPlan>,
    /// Primary and unique keys, by column name.
    pub keys: Vec<Vec<String>>,
    pub foreign_keys: Vec<ForeignKeyDef>,
}

impl TablePlan {
    /// The columns that get values, in insert order.
    pub fn generated(&self) -> impl Iterator<Item = &ColumnPlan> {
        self.columns
            .iter()
            .filter(|c| c.generator != Generator::Default)
    }

    pub fn column_mut(&mut self, name: &str) -> Option<&mut ColumnPlan> {
        self.columns.iter_mut().find(|c| c.name == name)
    }

    /// Problems the plan will run into, in plain words: a NOT NULL column that gets NULL or
    /// nothing, a unique column whose generator cannot give enough distinct values.
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in &self.columns {
            let name = &c.name;
            match &c.generator {
                Generator::Default if !c.has_default && !c.nullable => out.push(format!(
                    "{name} has no default and is NOT NULL: choose a generator for it"
                )),
                Generator::Null if !c.nullable => {
                    out.push(format!("{name} is NOT NULL but set to NULL"));
                }
                _ if c.null_ratio > 0.0 && !c.nullable => {
                    out.push(format!("{name} is NOT NULL but gets NULL in some rows"));
                }
                Generator::List(_) | Generator::Fake(Fake::Bool) if c.unique => out.push(format!(
                    "{name} must be unique, but its generator has few values: rows may run out"
                )),
                _ => {}
            }
        }
        out
    }
}

/// The plan SaveSlot suggests for `desc`: a generator for each column from its type and name.
pub fn plan_table(engine: EngineKind, desc: &TableDescription) -> TablePlan {
    let pk: Vec<String> = desc
        .primary_key
        .as_ref()
        .map(|k| k.columns.clone())
        .unwrap_or_default();
    let mut keys: Vec<Vec<String>> = Vec::new();
    if !pk.is_empty() {
        keys.push(pk.clone());
    }
    keys.extend(desc.unique_keys.iter().map(|k| k.columns.clone()));
    let single_unique: HashSet<&str> = keys
        .iter()
        .filter(|k| k.len() == 1)
        .filter_map(|k| k.first().map(String::as_str))
        .collect();
    let columns = desc
        .columns
        .iter()
        .map(|c| {
            let fk = desc.foreign_keys.iter().enumerate().find_map(|(i, f)| {
                f.columns
                    .iter()
                    .position(|x| *x == c.name)
                    .map(|part| (i, part))
            });
            plan_column(
                engine,
                c,
                fk,
                single_unique.contains(c.name.as_str()),
                pk.len() == 1 && pk.first() == Some(&c.name),
            )
        })
        .collect();
    TablePlan {
        schema: desc.object.schema.clone(),
        table: desc.object.name.clone(),
        columns,
        keys,
        foreign_keys: desc.foreign_keys.clone(),
    }
}

fn scalar_of(engine: EngineKind, c: &ColumnDef) -> Scalar {
    // MySQL and MariaDB have no boolean type; `tinyint(1)` is how they spell one.
    let family = matches!(engine, EngineKind::MySql | EngineKind::MariaDb);
    if family && c.type_name.trim().eq_ignore_ascii_case("tinyint(1)") {
        return Scalar::Bool;
    }
    let meta = ColumnMeta {
        name: c.name.clone(),
        type_oid: c.type_oid,
        type_name: Some(c.type_name.clone()),
        origin: None,
    };
    match TypeCategory::of_column(dialect_for(engine), &meta) {
        TypeCategory::Scalar(s) => s,
        // Arrays and ranges are not generated.
        _ => Scalar::Other,
    }
}

/// `n` of `varchar(n)`, `character varying(n)`, `char(n)`, `character(n)`, `string(n)`.
fn text_length(type_name: &str) -> Option<usize> {
    let t = type_name.to_ascii_lowercase();
    let open = t.find('(')?;
    let close = t[open..].find(')')? + open;
    let base = t[..open].trim();
    if !matches!(
        base,
        "varchar" | "character varying" | "char" | "character" | "bpchar" | "string" | "nvarchar"
    ) {
        return None;
    }
    t[open + 1..close].trim().parse().ok().filter(|n| *n > 0)
}

/// `(precision, scale)` of `numeric(p, s)` / `decimal(p, s)`.
fn numeric_precision(type_name: &str) -> Option<(u32, u32)> {
    let t = type_name.to_ascii_lowercase();
    let open = t.find('(')?;
    let close = t[open..].find(')')? + open;
    let inner = &t[open + 1..close];
    let (p, s) = inner.split_once(',').unwrap_or((inner, "0"));
    Some((p.trim().parse().ok()?, s.trim().parse().ok()?))
}

fn plan_column(
    engine: EngineKind,
    c: &ColumnDef,
    fk: Option<(usize, usize)>,
    unique: bool,
    single_pk: bool,
) -> ColumnPlan {
    let scalar = scalar_of(engine, c);
    let generated = matches!(c.generated, Generated::Stored(_) | Generated::Virtual(_));
    // SQLite fills an `INTEGER PRIMARY KEY` (the rowid) itself.
    let sqlite_rowid = engine == EngineKind::Sqlite
        && single_pk
        && c.type_name.trim().eq_ignore_ascii_case("integer");
    let has_default = c.default.is_some()
        || generated
        || sqlite_rowid
        || matches!(
            c.generated,
            Generated::IdentityAlways | Generated::IdentityByDefault
        );
    let generator = if generated || c.hidden || matches!(c.generated, Generated::IdentityAlways) {
        Generator::Default
    } else if let Some((key, part)) = fk {
        Generator::ForeignKey { key, part }
    } else if single_pk && has_default {
        Generator::Default
    } else if single_pk && scalar == Scalar::Int {
        Generator::Sequence {
            start: None,
            step: 1,
        }
    } else {
        suggest(scalar, &c.name, &c.type_name, c.nullable, has_default)
    };
    ColumnPlan {
        name: c.name.clone(),
        type_name: c.type_name.clone(),
        scalar,
        nullable: c.nullable,
        has_default,
        max_len: text_length(&c.type_name),
        generator,
        null_ratio: 0.0,
        unique,
    }
}

fn suggest(
    scalar: Scalar,
    name: &str,
    type_name: &str,
    nullable: bool,
    has_default: bool,
) -> Generator {
    let n = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    let today_range = Generator::Date {
        from: days_from_civil(2020, 1, 1),
        to: days_from_civil(2026, 12, 31),
    };
    match scalar {
        Scalar::Text => Generator::Fake(if has(&["email", "e_mail", "mail"]) {
            Fake::Email
        } else if has(&["first_name", "firstname", "given"]) {
            Fake::FirstName
        } else if has(&["last_name", "lastname", "surname", "family_name"]) {
            Fake::LastName
        } else if has(&["username", "user_name", "login", "handle"]) {
            Fake::Username
        } else if has(&["phone", "mobile", "tel", "fax"]) {
            Fake::Phone
        } else if has(&["city", "town"]) {
            Fake::City
        } else if has(&["country", "nation"]) {
            Fake::Country
        } else if has(&["zip", "postal", "postcode"]) {
            Fake::PostalCode
        } else if has(&["street", "address", "addr"]) {
            Fake::Street
        } else if has(&[
            "company",
            "organization",
            "organisation",
            "employer",
            "vendor",
        ]) {
            Fake::Company
        } else if has(&["url", "website", "link", "homepage"]) {
            Fake::Url
        } else if has(&["uuid", "guid"]) {
            Fake::Uuid
        } else if has(&[
            "description",
            "comment",
            "note",
            "body",
            "text",
            "content",
            "summary",
        ]) {
            Fake::Sentence
        } else if has(&["name"]) {
            Fake::FullName
        } else {
            Fake::Words
        }),
        Scalar::Int => {
            let t = type_name.to_ascii_lowercase();
            let small = t.contains("smallint") || t.contains("int2");
            // MySQL's one-byte and year types hold little.
            if t.starts_with("tinyint") {
                Generator::Integer { min: 0, max: 127 }
            } else if t.starts_with("year") {
                Generator::Integer {
                    min: 1990,
                    max: 2026,
                }
            } else if has(&["age"]) {
                Generator::Integer { min: 18, max: 90 }
            } else if has(&["year"]) {
                Generator::Integer {
                    min: 1990,
                    max: 2026,
                }
            } else if small {
                Generator::Integer { min: 0, max: 1000 }
            } else {
                Generator::Integer {
                    min: 0,
                    max: 100_000,
                }
            }
        }
        Scalar::Numeric => match numeric_precision(type_name) {
            Some((p, s)) => {
                let digits = p.saturating_sub(s).min(6);
                let max = 10f64.powi(digits as i32) - 1.0;
                Generator::Decimal {
                    min: 0.0,
                    max: max.max(0.0),
                    scale: s.min(12),
                }
            }
            None => Generator::Decimal {
                min: 0.0,
                max: 10_000.0,
                scale: 2,
            },
        },
        Scalar::Float32 | Scalar::Float64 => Generator::Decimal {
            min: 0.0,
            max: 1000.0,
            scale: 3,
        },
        Scalar::Bool => Generator::Fake(Fake::Bool),
        Scalar::Uuid => Generator::Fake(Fake::Uuid),
        Scalar::Date => today_range,
        Scalar::Timestamp | Scalar::TimestampTz => Generator::Timestamp {
            from: days_from_civil(2020, 1, 1),
            to: days_from_civil(2026, 12, 31),
        },
        Scalar::Time | Scalar::TimeTz => Generator::Fake(Fake::Time),
        Scalar::Interval => Generator::Fake(Fake::Interval),
        Scalar::Json => Generator::Fake(Fake::Json),
        Scalar::Bytes => Generator::Fake(Fake::Bytes),
        Scalar::Inet => Generator::Fake(Fake::Ip),
        Scalar::Cidr => Generator::Fake(Fake::Cidr),
        // SQLite columns without a declared type take anything.
        Scalar::Other if type_name.trim().is_empty() => Generator::Fake(Fake::Words),
        Scalar::Geometry | Scalar::Other => {
            if has_default || nullable {
                Generator::Default
            } else {
                Generator::Null
            }
        }
    }
}

// ---- SQL for the runner -----------------------------------------------------------------------

/// `expr` read as text. MySQL and MariaDB have no `TEXT` cast and send every value as text
/// anyway, binary keys as `\x` and hex.
fn as_text(engine: EngineKind, expr: &str) -> String {
    match engine {
        EngineKind::MySql | EngineKind::MariaDb => expr.to_owned(),
        _ => format!("CAST({expr} AS TEXT)"),
    }
}

/// The current maximum of `column` as text (`NULL` for an empty table).
pub fn max_sql(
    engine: EngineKind,
    schema: &str,
    table: &str,
    column: &str,
) -> Result<String, CoreError> {
    let d = dialect_for(engine);
    let max = format!("max({})", d.quote_ident(column)?);
    Ok(format!(
        "SELECT {} FROM {}.{}",
        as_text(engine, &max),
        d.quote_ident(schema)?,
        d.quote_ident(table)?
    ))
}

/// Up to [`SAMPLE_KEYS`] distinct existing keys `fk` references, each part as text.
pub fn sample_keys_sql(engine: EngineKind, fk: &ForeignKeyDef) -> Result<String, CoreError> {
    let d = dialect_for(engine);
    let cols = fk
        .ref_columns
        .iter()
        .map(|c| d.quote_ident(c))
        .collect::<Result<Vec<_>, _>>()?;
    let select = cols
        .iter()
        .map(|c| as_text(engine, c))
        .collect::<Vec<_>>()
        .join(", ");
    let filter = cols
        .iter()
        .map(|c| format!("{c} IS NOT NULL"))
        .collect::<Vec<_>>()
        .join(" AND ");
    Ok(format!(
        "SELECT DISTINCT {select} FROM {}.{} WHERE {filter} LIMIT {SAMPLE_KEYS}",
        d.quote_ident(&fk.ref_schema)?,
        d.quote_ident(&fk.ref_table)?
    ))
}

/// Set every `Sequence` without a start to continue after `max` (the column's current maximum
/// as text, `None` for an empty table).
pub fn resolve_sequence(plan: &mut ColumnPlan, max: Option<&str>) {
    if let Generator::Sequence { start, step } = &mut plan.generator
        && start.is_none()
    {
        let current = max.and_then(|m| m.trim().parse::<i64>().ok());
        *start = Some(match current {
            Some(m) if *step > 0 => m.saturating_add(1),
            Some(m) => m.saturating_sub(1),
            None => 1,
        });
    }
}

// ---- foreign-key order ------------------------------------------------------------------------

pub type TableName = (String, String);

/// `tables` in an order where every table comes after the tables it references (self references
/// are ignored). `Err` names the tables of a cycle.
pub fn fk_order(
    tables: &[TableName],
    references: &[(TableName, TableName)],
) -> Result<Vec<usize>, Vec<String>> {
    let index: HashMap<&TableName, usize> =
        tables.iter().enumerate().map(|(i, t)| (t, i)).collect();
    let mut needs = vec![0usize; tables.len()];
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); tables.len()];
    let mut seen = HashSet::new();
    for (from, to) in references {
        if from == to {
            continue;
        }
        if let (Some(&f), Some(&t)) = (index.get(from), index.get(to))
            && seen.insert((f, t))
        {
            if let Some(n) = needs.get_mut(f) {
                *n += 1;
            }
            if let Some(u) = users.get_mut(t) {
                u.push(f);
            }
        }
    }
    let mut ready: Vec<usize> = (0..tables.len())
        .filter(|&i| needs.get(i) == Some(&0))
        .collect();
    ready.reverse();
    let mut order = Vec::with_capacity(tables.len());
    while let Some(t) = ready.pop() {
        order.push(t);
        for &u in users.get(t).map(Vec::as_slice).unwrap_or_default() {
            if let Some(n) = needs.get_mut(u) {
                *n -= 1;
                if *n == 0 {
                    ready.insert(0, u);
                }
            }
        }
    }
    if order.len() == tables.len() {
        Ok(order)
    } else {
        Err((0..tables.len())
            .filter(|i| !order.contains(i))
            .filter_map(|i| tables.get(i).map(|(s, t)| format!("{s}.{t}")))
            .collect())
    }
}

// ---- rows -------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GenError {
    #[error(
        "{table} has no rows for {column} to reference: fill {table} first, or let {column} be NULL"
    )]
    NothingToReference { table: String, column: String },
    #[error(
        "ran out of distinct values for the key ({key}) after {rows} rows: widen the range or list"
    )]
    Exhausted { key: String, rows: u64 },
}

/// One key's values in a row (`None` is NULL).
type KeyValue = Vec<Option<String>>;

/// Rows for one table plan: deterministic for a seed.
pub struct RowGenerator {
    plan: TablePlan,
    /// Indexes into `plan.columns` of the generated columns.
    columns: Vec<usize>,
    pools: HashMap<usize, Vec<Vec<String>>>,
    rng: Rng,
    /// A short run tag that makes unique text differ from earlier runs.
    tag: String,
    row: u64,
    /// For each key with every column generated: its positions in `columns`, and the values seen.
    keys: Vec<(Vec<usize>, HashSet<KeyValue>)>,
}

impl RowGenerator {
    /// `pools` holds the sampled keys of each foreign key (by index), as [`sample_keys_sql`]
    /// returns them.
    pub fn new(
        plan: TablePlan,
        seed: u64,
        pools: HashMap<usize, Vec<Vec<String>>>,
    ) -> Result<Self, GenError> {
        let columns: Vec<usize> = plan
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| c.generator != Generator::Default)
            .map(|(i, _)| i)
            .collect();
        for c in &plan.columns {
            if let Generator::ForeignKey { key, .. } = c.generator
                && pools.get(&key).is_none_or(Vec::is_empty)
                && !c.nullable
            {
                let table = plan
                    .foreign_keys
                    .get(key)
                    .map_or_else(String::new, |f| format!("{}.{}", f.ref_schema, f.ref_table));
                return Err(GenError::NothingToReference {
                    table,
                    column: c.name.clone(),
                });
            }
        }
        // Declared keys, and each column marked unique by itself.
        let mut wanted = plan.keys.clone();
        for c in plan.columns.iter().filter(|c| c.unique) {
            let single = vec![c.name.clone()];
            if !wanted.contains(&single) {
                wanted.push(single);
            }
        }
        let keys = wanted
            .iter()
            .filter_map(|k| {
                k.iter()
                    .map(|name| {
                        columns
                            .iter()
                            .position(|&i| plan.columns.get(i).is_some_and(|c| &c.name == name))
                    })
                    .collect::<Option<Vec<_>>>()
            })
            .map(|pos| (pos, HashSet::new()))
            .collect();
        const TAG: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let mut tag_rng = Rng::new(seed ^ 0x5EED);
        let tag = (0..4)
            .filter_map(|_| tag_rng.pick(TAG).map(|&b| b as char))
            .collect();
        Ok(Self {
            plan,
            columns,
            pools,
            rng: Rng::new(seed),
            tag,
            row: 0,
            keys,
        })
    }

    /// The generated columns, in the order of each row's cells.
    pub fn columns(&self) -> Vec<&ColumnPlan> {
        self.columns
            .iter()
            .filter_map(|&i| self.plan.columns.get(i))
            .collect()
    }

    /// The next row.
    pub fn next_row(&mut self) -> Result<Vec<Cell>, GenError> {
        let mut clash = 0;
        for _ in 0..ATTEMPTS {
            let row = self.try_row();
            let taken = self.keys.iter().position(|(pos, seen)| {
                let key = key_of(&row, pos);
                // NULLs never collide in a unique key.
                key.iter().all(Option::is_some) && seen.contains(&key)
            });
            if let Some(k) = taken {
                clash = k;
            } else {
                for (pos, seen) in &mut self.keys {
                    let key = key_of(&row, pos);
                    if key.iter().all(Option::is_some) {
                        seen.insert(key);
                    }
                }
                self.row += 1;
                return Ok(row
                    .into_iter()
                    .map(|v| v.map_or(Cell::Null, Cell::text))
                    .collect());
            }
        }
        let key = self
            .keys
            .get(clash)
            .map(|(pos, _)| {
                pos.iter()
                    .filter_map(|&p| self.columns.get(p))
                    .filter_map(|&i| self.plan.columns.get(i))
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        Err(GenError::Exhausted {
            key,
            rows: self.row,
        })
    }

    fn try_row(&mut self) -> Vec<Option<String>> {
        // One sampled key (or NULL) per foreign key, shared by its columns.
        let mut picked: HashMap<usize, Option<usize>> = HashMap::new();
        let n = self.row;
        let mut out = Vec::with_capacity(self.columns.len());
        for &i in &self.columns {
            let Some(c) = self.plan.columns.get(i) else {
                out.push(None);
                continue;
            };
            if let Generator::ForeignKey { key, part } = c.generator {
                let pool = self.pools.get(&key).map(Vec::as_slice).unwrap_or_default();
                let rng = &mut self.rng;
                let choice = *picked.entry(key).or_insert_with(|| {
                    if pool.is_empty() || (c.null_ratio > 0.0 && rng.unit() < c.null_ratio) {
                        None
                    } else {
                        Some(rng.next_u64() as usize % pool.len())
                    }
                });
                out.push(choice.and_then(|ix| pool.get(ix)?.get(part).cloned()));
                continue;
            }
            if c.null_ratio > 0.0 && self.rng.unit() < c.null_ratio {
                out.push(None);
                continue;
            }
            out.push(value(c, &mut self.rng, n, &self.tag));
        }
        out
    }
}

fn key_of(row: &[Option<String>], pos: &[usize]) -> KeyValue {
    pos.iter().map(|&p| row.get(p).cloned().flatten()).collect()
}

/// `s` cut to `max` characters, keeping `suffix` whole at the end.
fn fit(s: String, suffix: &str, max: Option<usize>) -> String {
    match max {
        Some(m) => {
            let keep = m.saturating_sub(suffix.chars().count());
            let mut out: String = s.chars().take(keep).collect();
            out.push_str(suffix);
            out.chars().take(m).collect()
        }
        None => s + suffix,
    }
}

fn value(c: &ColumnPlan, rng: &mut Rng, n: u64, tag: &str) -> Option<String> {
    let text_like = matches!(c.scalar, Scalar::Text | Scalar::Other);
    // Unique free text gets the run tag and row number, so it cannot repeat.
    let suffix = |base: String| -> String {
        if c.unique {
            fit(base, &format!("-{tag}{n}"), c.max_len)
        } else {
            fit(base, "", c.max_len)
        }
    };
    let v = match &c.generator {
        Generator::Default | Generator::Null | Generator::ForeignKey { .. } => return None,
        Generator::Sequence { start, step } => {
            let v = start
                .unwrap_or(1)
                .saturating_add(step.saturating_mul(n as i64));
            fit(v.to_string(), "", c.max_len)
        }
        Generator::Integer { min, max } => rng.range(*min, *max).to_string(),
        Generator::Decimal { min, max, scale } => {
            let v = min + rng.unit() * (max - min);
            format!("{v:.prec$}", prec = *scale as usize)
        }
        Generator::List(items) => fit(rng.pick(items).cloned().unwrap_or_default(), "", c.max_len),
        Generator::Pattern(p) => fit(pattern(p, rng), "", c.max_len),
        Generator::Date { from, to } => date_text(rng.range(*from, *to)),
        Generator::Timestamp { from, to } => {
            let day = rng.range(*from, *to);
            let secs = rng.range(0, 86_399);
            let tz = if c.scalar == Scalar::TimestampTz {
                "+00"
            } else {
                ""
            };
            format!(
                "{} {:02}:{:02}:{:02}{tz}",
                date_text(day),
                secs / 3600,
                secs / 60 % 60,
                secs % 60
            )
        }
        Generator::Fake(f) => {
            let v = fake(*f, rng, c.scalar);
            match f {
                Fake::Email if c.unique => {
                    let (local, domain) = v.split_once('@').unwrap_or((v.as_str(), "example.com"));
                    let tail = format!(".{tag}{n}@{domain}");
                    fit(local.to_owned(), &tail, c.max_len)
                }
                Fake::Uuid
                | Fake::Bool
                | Fake::Time
                | Fake::Interval
                | Fake::Json
                | Fake::Bytes
                | Fake::Ip
                | Fake::Cidr => v,
                _ if text_like => suffix(v),
                _ => v,
            }
        }
    };
    // Whatever the generator, text never exceeds the column.
    let v = if text_like { fit(v, "", c.max_len) } else { v };
    Some(v)
}

fn pattern(p: &str, rng: &mut Rng) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut out = String::with_capacity(p.len());
    let mut chars = p.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '#' => out.push(char::from(b'0' + rng.range(0, 9) as u8)),
            '?' => out.extend(rng.pick(LETTERS).map(|&b| b as char)),
            '*' => out.extend(rng.pick(ALNUM).map(|&b| b as char)),
            '\\' => out.extend(chars.next()),
            other => out.push(other),
        }
    }
    out
}

const FIRST: &[&str] = &[
    "Ada", "Alan", "Amara", "Ana", "Bjorn", "Carlos", "Chen", "Chloe", "Dmitri", "Elena", "Emeka",
    "Fatima", "Grace", "Hana", "Ines", "Ivan", "Jamal", "Jun", "Kai", "Lena", "Luca", "Maya",
    "Mei", "Noah", "Olga", "Omar", "Priya", "Rafael", "Sara", "Tomas", "Yuki", "Zoe",
];
const LAST: &[&str] = &[
    "Abara", "Berg", "Costa", "Dubois", "Eriksen", "Fischer", "Garcia", "Haddad", "Ito", "Jensen",
    "Kowalski", "Lopez", "Martin", "Nakamura", "Novak", "Okafor", "Patel", "Quinn", "Rossi",
    "Schmidt", "Silva", "Tanaka", "Usman", "Vargas", "Wang", "Weber", "Xu", "Yilmaz", "Zhang",
];
const CITIES: &[&str] = &[
    "Accra", "Austin", "Berlin", "Bogota", "Cairo", "Dublin", "Hanoi", "Helsinki", "Lagos", "Lima",
    "Lisbon", "Lyon", "Madrid", "Manila", "Montreal", "Mumbai", "Nairobi", "Osaka", "Oslo",
    "Porto", "Prague", "Seoul", "Sydney", "Toronto", "Valencia", "Warsaw", "Zurich",
];
const COUNTRIES: &[&str] = &[
    "Argentina",
    "Australia",
    "Brazil",
    "Canada",
    "Chile",
    "Egypt",
    "Finland",
    "France",
    "Germany",
    "Ghana",
    "India",
    "Ireland",
    "Japan",
    "Kenya",
    "Mexico",
    "Nigeria",
    "Norway",
    "Peru",
    "Philippines",
    "Poland",
    "Portugal",
    "South Korea",
    "Spain",
    "Sweden",
    "Vietnam",
];
const STREETS: &[&str] = &[
    "Main Street",
    "Oak Avenue",
    "Maple Road",
    "Station Road",
    "High Street",
    "Park Lane",
    "River Walk",
    "Hill Street",
    "Church Road",
    "Mill Lane",
    "Garden Way",
    "Harbour View",
];
const COMPANY_A: &[&str] = &[
    "Acme", "Blue", "Bright", "Cedar", "Delta", "Granite", "Harbor", "Lumen", "North", "Orbit",
    "Pioneer", "Quartz", "Silver", "Summit", "Vertex",
];
const COMPANY_B: &[&str] = &[
    "Labs",
    "Systems",
    "Foods",
    "Logistics",
    "Media",
    "Works",
    "Partners",
    "Analytics",
    "Energy",
    "Studio",
    "Holdings",
    "Health",
];
const WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
    "enim",
    "ad",
    "minim",
    "veniam",
    "quis",
    "nostrud",
    "exercitation",
    "ullamco",
    "laboris",
    "nisi",
    "aliquip",
    "commodo",
    "consequat",
];

fn pick(rng: &mut Rng, items: &[&str]) -> String {
    rng.pick(items)
        .map_or_else(String::new, |s| (*s).to_owned())
}

fn words(rng: &mut Rng, n: i64) -> String {
    (0..n)
        .map(|_| pick(rng, WORDS))
        .collect::<Vec<_>>()
        .join(" ")
}

fn fake(f: Fake, rng: &mut Rng, scalar: Scalar) -> String {
    match f {
        Fake::FirstName => pick(rng, FIRST),
        Fake::LastName => pick(rng, LAST),
        Fake::FullName => format!("{} {}", pick(rng, FIRST), pick(rng, LAST)),
        Fake::Username => format!("{}{}", pick(rng, FIRST).to_lowercase(), rng.range(1, 999)),
        Fake::Email => format!(
            "{}.{}@example.com",
            pick(rng, FIRST).to_lowercase(),
            pick(rng, LAST).to_lowercase()
        ),
        Fake::Phone => format!(
            "+1 555 {:03} {:04}",
            rng.range(100, 999),
            rng.range(0, 9999)
        ),
        Fake::Street => format!("{} {}", rng.range(1, 250), pick(rng, STREETS)),
        Fake::City => pick(rng, CITIES),
        Fake::Country => pick(rng, COUNTRIES),
        Fake::PostalCode => format!("{:05}", rng.range(1000, 99_999)),
        Fake::Company => format!("{} {}", pick(rng, COMPANY_A), pick(rng, COMPANY_B)),
        Fake::Url => format!(
            "https://{}.example.com/{}",
            pick(rng, COMPANY_A).to_lowercase(),
            pick(rng, WORDS)
        ),
        Fake::Words => {
            let n = rng.range(1, 3);
            words(rng, n)
        }
        Fake::Sentence => {
            let n = rng.range(6, 14);
            let mut s = words(rng, n);
            if let Some(first) = s.get(..1) {
                s = first.to_uppercase() + s.get(1..).unwrap_or_default();
            }
            s + "."
        }
        Fake::Uuid => {
            let (a, b) = (rng.next_u64(), rng.next_u64());
            // Version 4, variant 1.
            let a = (a & 0xFFFF_FFFF_FFFF_0FFF) | 0x4000;
            let b = (b & 0x3FFF_FFFF_FFFF_FFFF) | 0x8000_0000_0000_0000;
            format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                a >> 32,
                (a >> 16) & 0xFFFF,
                a & 0xFFFF,
                b >> 48,
                b & 0xFFFF_FFFF_FFFF
            )
        }
        Fake::Bool => if rng.next_u64() & 1 == 0 {
            "false"
        } else {
            "true"
        }
        .to_owned(),
        Fake::Time => {
            let s = rng.range(0, 86_399);
            let tz = if scalar == Scalar::TimeTz { "+00" } else { "" };
            format!("{:02}:{:02}:{:02}{tz}", s / 3600, s / 60 % 60, s % 60)
        }
        Fake::Interval => format!("{} days {:02}:00:00", rng.range(0, 90), rng.range(0, 23)),
        Fake::Json => format!(
            "{{\"id\": {}, \"tag\": \"{}\"}}",
            rng.range(1, 10_000),
            pick(rng, WORDS)
        ),
        Fake::Bytes => {
            let mut s = String::from("\\x");
            for _ in 0..8 {
                s.push_str(&format!("{:02x}", rng.range(0, 255)));
            }
            s
        }
        Fake::Ip => format!(
            "10.{}.{}.{}",
            rng.range(0, 255),
            rng.range(0, 255),
            rng.range(1, 254)
        ),
        Fake::Cidr => format!("10.{}.{}.0/24", rng.range(0, 255), rng.range(0, 255)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::{KeyDef, RowIdentity};
    use crate::schema::RelationKind;
    use proptest::prelude::*;

    #[test]
    fn mysql_types_get_values_their_ranges_can_hold() {
        let d = desc(
            vec![
                col("active", "tinyint(1)", 0, false),
                col("level", "tinyint", 0, false),
                col("kind", "tinyint unsigned", 0, false),
                col("made", "year", 0, false),
            ],
            &[],
            vec![],
            vec![],
        );
        for engine in [EngineKind::MySql, EngineKind::MariaDb] {
            let plan = plan_table(engine, &d);
            let g: Vec<&Generator> = plan.columns.iter().map(|c| &c.generator).collect();
            assert_eq!(*g[0], Generator::Fake(Fake::Bool), "{engine:?}");
            assert_eq!(*g[1], Generator::Integer { min: 0, max: 127 });
            assert_eq!(*g[2], Generator::Integer { min: 0, max: 127 });
            assert_eq!(
                *g[3],
                Generator::Integer {
                    min: 1990,
                    max: 2026
                }
            );
        }
    }

    fn col(name: &str, type_name: &str, oid: u32, nullable: bool) -> ColumnDef {
        ColumnDef {
            ordinal: 1,
            name: name.into(),
            type_name: type_name.into(),
            type_oid: oid,
            nullable,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    fn key(cols: &[&str]) -> KeyDef {
        KeyDef {
            name: "k".into(),
            columns: cols.iter().map(|s| s.to_string()).collect(),
            definition: String::new(),
        }
    }

    fn fk(cols: &[&str], table: &str, ref_cols: &[&str]) -> ForeignKeyDef {
        ForeignKeyDef {
            name: format!("fk_{table}"),
            schema: "app".into(),
            table: "orders".into(),
            columns: cols.iter().map(|s| s.to_string()).collect(),
            ref_schema: "app".into(),
            ref_table: table.into(),
            ref_columns: ref_cols.iter().map(|s| s.to_string()).collect(),
            on_update: String::new(),
            on_delete: String::new(),
            definition: String::new(),
        }
    }

    fn desc(
        columns: Vec<ColumnDef>,
        pk: &[&str],
        uniques: Vec<KeyDef>,
        fks: Vec<ForeignKeyDef>,
    ) -> TableDescription {
        TableDescription {
            object: crate::ObjectRef {
                database: "db".into(),
                schema: "app".into(),
                name: "orders".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns,
            primary_key: (!pk.is_empty()).then(|| key(pk)),
            unique_keys: uniques,
            foreign_keys: fks,
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: RowIdentity::None {
                reason: String::new(),
            },
        }
    }

    fn orders() -> TableDescription {
        let mut serial = col("id", "integer", 23, false);
        serial.default = Some("nextval('orders_id_seq')".into());
        desc(
            vec![
                serial,
                col("customer_id", "integer", 23, false),
                col("email", "character varying(24)", 1043, false),
                col("first_name", "text", 25, true),
                col("total", "numeric(8,2)", 1700, false),
                col("placed_on", "date", 1082, false),
                col("paid", "boolean", 16, false),
                col("ref", "uuid", 2950, false),
                col("shape", "geometry", 0, true),
            ],
            &["id"],
            vec![key(&["email"])],
            vec![fk(&["customer_id"], "customers", &["id"])],
        )
    }

    #[test]
    fn suggestions_follow_type_name_and_keys() {
        let p = plan_table(EngineKind::Postgres, &orders());
        let g: Vec<(String, GenKind, bool)> = p
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.generator.kind(), c.unique))
            .collect();
        assert_eq!(
            g,
            [
                ("id".to_owned(), GenKind::Default, true),
                ("customer_id".to_owned(), GenKind::ForeignKey, false),
                ("email".to_owned(), GenKind::Fake(Fake::Email), true),
                (
                    "first_name".to_owned(),
                    GenKind::Fake(Fake::FirstName),
                    false
                ),
                ("total".to_owned(), GenKind::Decimal, false),
                ("placed_on".to_owned(), GenKind::Date, false),
                ("paid".to_owned(), GenKind::Fake(Fake::Bool), false),
                ("ref".to_owned(), GenKind::Fake(Fake::Uuid), false),
                ("shape".to_owned(), GenKind::Default, false),
            ]
        );
        assert_eq!(p.columns[2].max_len, Some(24));
        assert_eq!(
            p.columns[4].generator,
            Generator::Decimal {
                min: 0.0,
                max: 999_999.0,
                scale: 2
            }
        );
        assert!(p.warnings().is_empty(), "{:?}", p.warnings());
        // An integer key without a default continues after the maximum; SQLite's rowid fills itself.
        let mut d = orders();
        d.columns[0].default = None;
        let p = plan_table(EngineKind::Postgres, &d);
        assert_eq!(
            p.columns[0].generator,
            Generator::Sequence {
                start: None,
                step: 1
            }
        );
        d.columns[0].type_name = "INTEGER".into();
        let p = plan_table(EngineKind::Sqlite, &d);
        assert_eq!(p.columns[0].generator, Generator::Default);
    }

    #[test]
    fn parameters_read_back_what_they_show() {
        let cases = [
            Generator::Sequence {
                start: None,
                step: 1,
            },
            Generator::Sequence {
                start: Some(10),
                step: -2,
            },
            Generator::Integer { min: -5, max: 5 },
            Generator::Decimal {
                min: 0.5,
                max: 9.5,
                scale: 3,
            },
            Generator::List(vec!["a".into(), "b c".into()]),
            Generator::Pattern("??-####".into()),
            Generator::Date {
                from: parse_date("2024-02-29").unwrap(),
                to: parse_date("2025-01-01").unwrap(),
            },
        ];
        for g in cases {
            assert_eq!(Generator::parse(g.kind(), &g.params()).unwrap(), g);
        }
        assert!(Generator::parse(GenKind::Integer, "5..1").is_err());
        assert!(Generator::parse(GenKind::Date, "2023-02-29..2024-01-01").is_err());
        assert!(Generator::parse(GenKind::Sequence, "1, 0").is_err());
        assert!(Generator::parse(GenKind::List, " , ").is_err());
        assert!(Generator::parse(GenKind::ForeignKey, "").is_err());
    }

    #[test]
    fn every_kind_but_foreign_keys_parses_its_default_parameters() {
        for k in GenKind::ALL {
            let parsed = Generator::parse(k, k.default_params());
            assert_eq!(parsed.is_ok(), k != GenKind::ForeignKey, "{k:?}");
        }
    }

    #[test]
    fn dates_round_trip() {
        for days in [-719_468, -1, 0, 59, 10_957, 19_782, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(parse_date("2000-02-29"), Some(11_016));
    }

    #[test]
    fn foreign_keys_take_sampled_keys_and_composite_parts_stay_together() {
        let d = desc(
            vec![
                col("id", "integer", 23, false),
                col("a", "integer", 23, false),
                col("b", "text", 25, false),
            ],
            &["id"],
            vec![],
            vec![fk(&["a", "b"], "parent", &["x", "y"])],
        );
        let plan = plan_table(EngineKind::Postgres, &d);
        let pool = vec![
            vec!["1".into(), "one".into()],
            vec!["2".into(), "two".into()],
        ];
        let mut g = RowGenerator::new(plan.clone(), 7, [(0, pool)].into()).unwrap();
        for _ in 0..100 {
            let r = g.next_row().unwrap();
            let pair = (
                r[1].as_str().unwrap().to_owned(),
                r[2].as_str().unwrap().to_owned(),
            );
            assert!(pair == ("1".into(), "one".into()) || pair == ("2".into(), "two".into()));
        }
        // Nothing to reference for a NOT NULL key.
        let err = RowGenerator::new(plan, 7, HashMap::new()).err().unwrap();
        assert!(err.to_string().contains("app.parent"), "{err}");
    }

    #[test]
    fn a_composite_key_never_repeats_and_runs_out_with_a_clear_error() {
        let d = desc(
            vec![
                col("a", "integer", 23, false),
                col("b", "integer", 23, false),
            ],
            &["a", "b"],
            vec![],
            vec![],
        );
        let mut plan = plan_table(EngineKind::Postgres, &d);
        for c in &mut plan.columns {
            c.generator = Generator::Integer { min: 1, max: 3 };
        }
        let mut g = RowGenerator::new(plan, 1, HashMap::new()).unwrap();
        let mut seen = HashSet::new();
        for _ in 0..9 {
            let r = g.next_row().unwrap();
            assert!(seen.insert(r));
        }
        let err = g.next_row().unwrap_err();
        assert_eq!(
            err,
            GenError::Exhausted {
                key: "a, b".into(),
                rows: 9
            }
        );
    }

    #[test]
    fn the_same_seed_gives_the_same_rows() {
        let plan = plan_table(EngineKind::Postgres, &orders());
        let pool: HashMap<_, _> = [(0, vec![vec!["5".to_owned()]])].into();
        let rows = |seed| {
            let mut g = RowGenerator::new(plan.clone(), seed, pool.clone()).unwrap();
            (0..20).map(|_| g.next_row().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(rows(3), rows(3));
        assert_ne!(rows(3), rows(4));
    }

    #[test]
    fn fk_order_puts_referenced_tables_first_and_names_cycles() {
        let t = |s: &str| ("app".to_owned(), s.to_owned());
        let tables = [t("items"), t("orders"), t("customers"), t("products")];
        let refs = [
            (t("items"), t("orders")),
            (t("items"), t("products")),
            (t("orders"), t("customers")),
            (t("customers"), t("customers")),
        ];
        let order = fk_order(&tables, &refs).unwrap();
        let pos = |name: &str| order.iter().position(|&i| tables[i].1 == name).unwrap();
        assert!(pos("customers") < pos("orders"));
        assert!(pos("orders") < pos("items"));
        assert!(pos("products") < pos("items"));
        let cycle = [(t("orders"), t("customers")), (t("customers"), t("orders"))];
        assert_eq!(
            fk_order(&tables, &cycle).unwrap_err(),
            ["app.orders", "app.customers"]
        );
    }

    #[test]
    fn runner_sql_quotes_names() {
        let f = fk(&["c"], "Parent", &["Id"]);
        assert_eq!(
            sample_keys_sql(EngineKind::Postgres, &f).unwrap(),
            r#"SELECT DISTINCT CAST("Id" AS TEXT) FROM "app"."Parent" WHERE "Id" IS NOT NULL LIMIT 10000"#
        );
        assert_eq!(
            max_sql(EngineKind::Sqlite, "main", "t", "id").unwrap(),
            r#"SELECT CAST(max("id") AS TEXT) FROM "main"."t""#
        );
        let mut c = plan_table(EngineKind::Postgres, &orders())
            .columns
            .remove(0);
        c.generator = Generator::Sequence {
            start: None,
            step: 1,
        };
        resolve_sequence(&mut c, Some("41"));
        assert_eq!(
            c.generator,
            Generator::Sequence {
                start: Some(42),
                step: 1
            }
        );
    }

    fn arb_generator() -> impl Strategy<Value = Generator> {
        prop_oneof![
            Just(Generator::Null),
            (any::<i32>(), 1i64..5).prop_map(|(s, step)| Generator::Sequence {
                start: Some(s as i64),
                step
            }),
            (-1000i64..1000, 0i64..1000)
                .prop_map(|(min, w)| Generator::Integer { min, max: min + w }),
            (0u32..4).prop_map(|scale| Generator::Decimal {
                min: -10.0,
                max: 10.0,
                scale
            }),
            Just(Generator::Pattern("?#*-\\#".into())),
            prop::sample::select(GenKind::ALL.to_vec()).prop_filter_map("fake", |k| match k {
                GenKind::Fake(f) => Some(Generator::Fake(f)),
                _ => None,
            }),
            Just(Generator::Date {
                from: 0,
                to: 20_000
            }),
            Just(Generator::Timestamp {
                from: 0,
                to: 20_000
            }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        /// Values parse as their generator's type, stay in range and length, NULLs keep to
        /// their share, and unique columns never repeat.
        #[test]
        fn generated_values_respect_type_range_nulls_and_uniqueness(
            g in arb_generator(),
            ratio in 0.0f64..1.0,
            unique in any::<bool>(),
            max_len in prop::option::of(8usize..40),
            seed in any::<u64>(),
        ) {
            let scalar = match &g {
                Generator::Sequence { .. } | Generator::Integer { .. } => Scalar::Int,
                Generator::Decimal { .. } => Scalar::Numeric,
                Generator::Date { .. } => Scalar::Date,
                Generator::Timestamp { .. } => Scalar::Timestamp,
                _ => Scalar::Text,
            };
            let plan = TablePlan {
                schema: "s".into(),
                table: "t".into(),
                columns: vec![ColumnPlan {
                    name: "c".into(),
                    type_name: "x".into(),
                    scalar,
                    nullable: true,
                    has_default: false,
                    max_len: if scalar == Scalar::Text { max_len } else { None },
                    generator: g.clone(),
                    null_ratio: if unique { 0.0 } else { ratio },
                    unique: unique && matches!(scalar, Scalar::Text) && !matches!(g, Generator::Fake(Fake::Bool | Fake::Uuid | Fake::Time | Fake::Interval | Fake::Json | Fake::Bytes | Fake::Ip | Fake::Cidr)),
                }],
                keys: vec![],
                foreign_keys: vec![],
            };
            let col = plan.columns[0].clone();
            let mut rows = RowGenerator::new(plan, seed, HashMap::new()).unwrap();
            let (mut nulls, mut seen) = (0usize, HashSet::new());
            const N: usize = 400;
            for _ in 0..N {
                let row = rows.next_row().unwrap();
                let Some(v) = row[0].as_str() else { nulls += 1; continue };
                if let Some(m) = col.max_len {
                    prop_assert!(v.chars().count() <= m, "{v:?} longer than {m}");
                }
                if col.unique {
                    prop_assert!(seen.insert(v.to_owned()), "{v:?} repeated");
                }
                match &g {
                    Generator::Integer { min, max } => {
                        let n: i64 = v.parse().unwrap();
                        prop_assert!((*min..=*max).contains(&n));
                    }
                    Generator::Decimal { min, max, scale } => {
                        let n: f64 = v.parse().unwrap();
                        prop_assert!(n >= *min - 1e-9 && n <= *max + 1e-9);
                        prop_assert_eq!(v.split('.').nth(1).map_or(0, str::len), *scale as usize);
                    }
                    Generator::Date { .. } => prop_assert!(parse_date(v).is_some(), "{v}"),
                    Generator::Timestamp { .. } => prop_assert!(parse_date(&v[..10]).is_some(), "{v}"),
                    Generator::Fake(Fake::Uuid) if col.max_len.is_none() => prop_assert_eq!(v.len(), 36),
                    Generator::Fake(Fake::Email) if col.max_len.is_none() => prop_assert!(v.contains('@')),
                    Generator::Pattern(_) => {
                        let b: Vec<char> = v.chars().collect();
                        prop_assert!(b[0].is_ascii_uppercase() && b[1].is_ascii_digit());
                        prop_assert!(v.ends_with("-#") || col.max_len.is_some());
                    }
                    _ => {}
                }
            }
            if matches!(g, Generator::Null) {
                prop_assert_eq!(nulls, N);
            } else {
                // Within 5 standard deviations of the expected share.
                let p = col.null_ratio;
                let sd = (N as f64 * p * (1.0 - p)).sqrt();
                prop_assert!(((nulls as f64) - N as f64 * p).abs() <= 5.0 * sd + 1.0, "{nulls} of {N} at {p}");
            }
        }
    }
}
