//! User extractors (Phase 13d, ADR-050): MiniJinja templates with `header()`, `row(row)` and
//! `footer()` macros, streamed batch by batch through the same [`RowWriter`] as the built-in
//! formats.
//!
//! Sandbox: no loader is installed (no `include`/`import` of files), the environment exposes no
//! file, network or process access, fuel bounds the work of each batch, the recursion depth is
//! MiniJinja's own limit, and what one macro call writes is capped. Errors carry the template
//! name and line.

mod helpers;

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use minijinja::{AutoEscape, Environment, Error, ErrorKind, UndefinedBehavior, Value, context};
use saveslot_core::value::{self, Scalar, TypeCategory};
use saveslot_core::{Cell, ColumnMeta, EngineKind, dialect_for};

use crate::format::RowWriter;

/// Fuel per row of a batch (ADR-050): far above what real templates use (about 66 for a
/// three-column row), so only runaway loops hit it.
pub const FUEL_PER_ROW: u64 = 10_000;
/// Rows that share one captured state (and one fuel budget).
const STATE_ROWS: usize = 5_000;
/// The most one macro call may write.
pub const MAX_CALL_OUTPUT: usize = 16 * 1024 * 1024;
/// Larger template files are refused.
pub const MAX_TEMPLATE_BYTES: usize = 256 * 1024;
/// The name templates are compiled under (errors say the file name instead).
const MAIN: &str = "template";

/// A template problem, with the 1-based line when MiniJinja knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    pub name: String,
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for TemplateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(l) => write!(f, "template {}, line {l}: {}", self.name, self.message),
            None => write!(f, "template {}: {}", self.name, self.message),
        }
    }
}

impl std::error::Error for TemplateError {}

impl TemplateError {
    fn new(name: &str, message: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            line: None,
            message: message.into(),
        }
    }

    fn from_jinja(name: &str, e: &Error) -> Self {
        let message = match e.kind() {
            ErrorKind::OutOfFuel => format!(
                "the template did too much work for one batch (more than {FUEL_PER_ROW} steps a \
                 row); is there a loop that never ends?"
            ),
            ErrorKind::TemplateNotFound => {
                "templates cannot include, import or extend other files".to_owned()
            }
            _ => match e.detail() {
                Some(d) => format!("{}: {d}", e.kind()),
                None => e.kind().to_string(),
            },
        };
        Self {
            name: name.to_owned(),
            line: e.line(),
            message,
        }
    }

    fn into_io(self) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, self.to_string())
    }
}

/// A compiled user extractor. Cheap to clone; compare by name and source.
#[derive(Clone)]
pub struct Template {
    name: Arc<str>,
    source: Arc<str>,
    extension: Arc<str>,
}

impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Template")
            .field("name", &self.name)
            .finish()
    }
}

impl PartialEq for Template {
    fn eq(&self, o: &Self) -> bool {
        self.name == o.name && self.source == o.source
    }
}

impl Eq for Template {}

impl Template {
    /// Check `source` and read its file extension (`{% set extension = "py" %}`, `txt` by
    /// default). A template without a `row` macro is refused with the expected shape.
    pub fn compile(name: &str, source: &str) -> Result<Self, TemplateError> {
        if source.len() > MAX_TEMPLATE_BYTES {
            return Err(TemplateError::new(
                name,
                "the template is larger than 256 KB",
            ));
        }
        let t = Self {
            name: name.into(),
            source: source.into(),
            extension: "txt".into(),
        };
        let env = t.environment(EngineKind::Postgres, Arc::default())?;
        let tpl = env
            .get_template(MAIN)
            .map_err(|e| TemplateError::from_jinja(name, &e))?;
        let captured = tpl
            .render_captured(context! { columns => Vec::<Value>::new(), source => Value::from(()) })
            .map_err(|e| TemplateError::from_jinja(name, &e))?;
        let st = captured.state();
        if st.lookup("row").is_none_or(|v| v.is_undefined()) {
            return Err(TemplateError::new(
                name,
                "the template needs a row macro: {% macro row(row) %}…{% endmacro %} \
                 (header() and footer() are optional)",
            ));
        }
        let extension = st
            .lookup("extension")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "txt".to_owned());
        Ok(Self {
            extension: extension.into(),
            ..t
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// The file extension the template asks for, without the dot.
    pub fn extension(&self) -> &str {
        &self.extension
    }

    /// A fresh sandboxed environment holding only this template. `written` counts what the
    /// current macro call has written through `{{ … }}`.
    fn environment(
        &self,
        dialect: EngineKind,
        written: Arc<AtomicUsize>,
    ) -> Result<Environment<'static>, TemplateError> {
        let mut env = Environment::new();
        env.set_fuel(Some(FUEL_PER_ROW * STATE_ROWS as u64));
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        // Output is not HTML: values are written as they are unless a helper escapes them.
        env.set_auto_escape_callback(|_| AutoEscape::None);
        env.set_formatter(move |out, state, value| {
            let before = written.load(Ordering::Relaxed);
            let text = helpers::display(value);
            if before + text.len() > MAX_CALL_OUTPUT {
                return Err(Error::new(
                    ErrorKind::InvalidOperation,
                    format!(
                        "one row (or the header or footer) wrote more than {} MB",
                        MAX_CALL_OUTPUT / 1024 / 1024
                    ),
                ));
            }
            written.store(before + text.len(), Ordering::Relaxed);
            let _ = state;
            out.write_str(&text)
                .map_err(|_| Error::new(ErrorKind::WriteFailure, "write failed"))
        });
        helpers::register(&mut env, dialect_for(dialect));
        env.add_template_owned(MAIN, self.source.to_string())
            .map_err(|e| TemplateError::from_jinja(&self.name, &e))?;
        Ok(env)
    }
}

/// The templates SaveSlot ships, as `(name, source)`. A user file with the same name replaces one.
pub const EXAMPLES: [(&str, &str); 5] = [
    (
        "Markdown (aligned)",
        include_str!("examples/markdown-aligned.jinja"),
    ),
    ("PHP array", include_str!("examples/php-array.jinja")),
    (
        "Python list of dicts",
        include_str!("examples/python-dicts.jinja"),
    ),
    ("COPY text format", include_str!("examples/copy-text.jinja")),
    (
        "Confluence table",
        include_str!("examples/confluence-table.jinja"),
    ),
];

/// How a column is described to templates.
fn category_name(c: TypeCategory) -> &'static str {
    match c {
        TypeCategory::Array(_) => "array",
        TypeCategory::Range(_) => "range",
        TypeCategory::Scalar(s) => match s {
            Scalar::Bool => "bool",
            Scalar::Int => "integer",
            Scalar::Numeric => "numeric",
            Scalar::Float32 | Scalar::Float64 => "float",
            Scalar::Text => "text",
            Scalar::Bytes => "bytes",
            Scalar::Uuid => "uuid",
            Scalar::Date => "date",
            Scalar::Time | Scalar::TimeTz => "time",
            Scalar::Timestamp | Scalar::TimestampTz => "timestamp",
            Scalar::Interval => "interval",
            Scalar::Json => "json",
            Scalar::Inet | Scalar::Cidr => "inet",
            Scalar::Geometry => "geometry",
            Scalar::Other => "other",
        },
    }
}

/// A cell as templates see it: booleans, integers and floats typed, NULL as `none`, everything
/// else (exact decimals included, so no digit is lost) as the text the server sent.
fn cell_value(cat: TypeCategory, cell: &Cell) -> Value {
    let Some(text) = cell.as_str() else {
        return Value::from(());
    };
    match value::parse(cat, text) {
        value::Value::Bool(b) => Value::from(b),
        value::Value::Int(i) => Value::from(i),
        value::Value::Float(f) => Value::from(f),
        _ => Value::from(text),
    }
}

/// What the template knows about where the rows come from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TemplateSource {
    /// `table`, `query` or `selection`.
    pub kind: &'static str,
    pub name: String,
    pub dialect: EngineKind,
}

pub struct TemplateWriter<W: Write> {
    out: W,
    template: Template,
    source: TemplateSource,
    columns: Value,
    kinds: Vec<TypeCategory>,
    row_takes_index: bool,
    row_index: u64,
    written: Arc<AtomicUsize>,
    /// The output cap of the whole writer (the clipboard limit for Copy as), if any.
    limit: Option<usize>,
    total: usize,
}

impl<W: Write> TemplateWriter<W> {
    pub fn new(out: W, template: Template, source: TemplateSource) -> Self {
        Self {
            out,
            template,
            source,
            columns: Value::from(()),
            kinds: Vec::new(),
            row_takes_index: false,
            row_index: 0,
            written: Arc::default(),
            limit: None,
            total: 0,
        }
    }

    /// Stop with an error once more than `bytes` have been written in all.
    pub fn with_limit(mut self, bytes: usize) -> Self {
        self.limit = Some(bytes);
        self
    }

    fn err(&self, e: &Error) -> io::Error {
        TemplateError::from_jinja(&self.template.name, e).into_io()
    }

    /// Run `f` with a fresh captured state (and a fresh fuel budget). The environment is built
    /// here and dropped with the state that borrows it.
    fn with_state(
        &mut self,
        f: impl FnOnce(&mut Self, &mut minijinja::Captured<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        let env = self
            .template
            .environment(self.source.dialect, self.written.clone())
            .map_err(TemplateError::into_io)?;
        let tpl = env.get_template(MAIN).map_err(|e| self.err(&e))?;
        let src = &self.source;
        let mut captured = tpl
            .render_captured(context! {
                columns => self.columns.clone(),
                source => context! {
                    kind => src.kind,
                    name => src.name.clone(),
                    dialect => src.dialect.display_name(),
                },
            })
            .map_err(|e| self.err(&e))?;
        f(self, &mut captured)
    }

    /// Call `name` (if the template defines it) and write what it returns.
    fn call(
        &mut self,
        c: &mut minijinja::Captured<'_>,
        name: &str,
        args: &[Value],
    ) -> io::Result<()> {
        if c.state().lookup(name).is_none_or(|v| v.is_undefined()) {
            return Ok(());
        }
        self.written.store(0, Ordering::Relaxed);
        let text = c
            .with_state_mut(|st| st.call_macro(name, args))
            .map_err(|e| self.err(&e))?;
        if text.len() > MAX_CALL_OUTPUT {
            return Err(TemplateError::new(
                &self.template.name,
                format!(
                    "{name}() wrote more than {} MB",
                    MAX_CALL_OUTPUT / 1024 / 1024
                ),
            )
            .into_io());
        }
        self.total += text.len();
        if let Some(limit) = self.limit
            && self.total > limit
        {
            return Err(io::Error::other(format!(
                "the output is larger than {} KB",
                limit / 1024
            )));
        }
        self.out.write_all(text.as_bytes())
    }
}

impl<W: Write> RowWriter for TemplateWriter<W> {
    fn begin(&mut self, columns: &[ColumnMeta]) -> io::Result<()> {
        let d = dialect_for(self.source.dialect);
        self.kinds = columns
            .iter()
            .map(|c| TypeCategory::of_column(d, c))
            .collect();
        self.columns = Value::from(
            columns
                .iter()
                .zip(&self.kinds)
                .map(|(c, k)| {
                    context! {
                        name => c.name.clone(),
                        type => c.type_name.clone().unwrap_or_default(),
                        category => category_name(*k),
                        nullable => Value::from(()),
                    }
                })
                .collect::<Vec<_>>(),
        );
        self.with_state(|w, c| {
            w.row_takes_index = c
                .state()
                .lookup("row")
                .and_then(|m| m.get_attr("arguments").ok())
                .and_then(|a| a.len())
                .is_some_and(|n| n >= 2);
            w.call(c, "header", &[])
        })
    }

    fn write_rows(&mut self, rows: &[Vec<Cell>]) -> io::Result<()> {
        for chunk in rows.chunks(STATE_ROWS) {
            self.with_state(|w, c| {
                for r in chunk {
                    let values: Vec<Value> = w
                        .kinds
                        .iter()
                        .enumerate()
                        .map(|(i, k)| cell_value(*k, r.get(i).unwrap_or(&Cell::Null)))
                        .collect();
                    let mut args = vec![Value::from(values)];
                    if w.row_takes_index {
                        args.push(Value::from(w.row_index));
                    }
                    w.call(c, "row", &args)?;
                    w.row_index += 1;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.with_state(|w, c| w.call(c, "footer", &[]))?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests;
