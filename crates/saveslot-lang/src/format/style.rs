//! The formatter's style (ADR-024) and its `code-style.toml` reader.

use toml::{Table, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Upper,
    Lower,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommaPosition {
    Trailing,
    Leading,
}

/// Where `AND` / `OR` go when a condition is split over lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorPosition {
    Leading,
    Trailing,
}

/// Whether a clause is split over lines: always, only when it does not fit, or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    Always,
    Auto,
    Never,
}

impl Wrap {
    pub(crate) fn force(self) -> Option<bool> {
        match self {
            Wrap::Always => Some(true),
            Wrap::Auto => None,
            Wrap::Never => Some(false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatStyle {
    pub keyword_case: Case,
    /// Unquoted identifiers only; quoted names never change.
    pub identifier_case: Case,
    pub function_case: Case,
    pub indent_size: usize,
    /// Commas between the items of a clause (select list, `GROUP BY`, `SET`, …). Lists inside
    /// parentheses always put the comma last.
    pub comma_position: CommaPosition,
    pub boolean_operator_position: OperatorPosition,
    pub max_line_width: usize,
    pub align_aliases: bool,
    pub align_set_equals: bool,
    pub blank_lines_between_statements: usize,
    pub select_list: Wrap,
    pub where_clause: Wrap,
    pub join: Wrap,
    pub values: Wrap,
}

impl Default for FormatStyle {
    fn default() -> Self {
        Self {
            keyword_case: Case::Upper,
            identifier_case: Case::Preserve,
            function_case: Case::Lower,
            indent_size: 4,
            comma_position: CommaPosition::Trailing,
            boolean_operator_position: OperatorPosition::Leading,
            max_line_width: 100,
            align_aliases: false,
            align_set_equals: false,
            blank_lines_between_statements: 1,
            select_list: Wrap::Auto,
            where_clause: Wrap::Auto,
            join: Wrap::Auto,
            values: Wrap::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StyleError {
    #[error("code-style.toml is not valid TOML: {0}")]
    Syntax(String),
    #[error("code-style.toml: unknown setting `{0}`")]
    UnknownKey(String),
    #[error("code-style.toml: `{key}` must be {expected}, not {got}")]
    Invalid {
        key: String,
        expected: String,
        got: String,
    },
}

impl FormatStyle {
    /// Read `code-style.toml`. Missing keys keep their defaults; unknown keys and wrong values are
    /// errors, so a typo is never silently ignored.
    pub fn from_toml(text: &str) -> Result<FormatStyle, StyleError> {
        let table: Table = text
            .parse()
            .map_err(|e: toml::de::Error| StyleError::Syntax(e.message().to_owned()))?;
        let mut style = FormatStyle::default();
        for (key, value) in &table {
            match key.as_str() {
                "keyword_case" => style.keyword_case = case(key, value)?,
                "identifier_case" => style.identifier_case = case(key, value)?,
                "function_case" => style.function_case = case(key, value)?,
                "indent_size" => style.indent_size = number(key, value, 1, 16)?,
                "max_line_width" => style.max_line_width = number(key, value, 40, 400)?,
                "blank_lines_between_statements" => {
                    style.blank_lines_between_statements = number(key, value, 0, 3)?;
                }
                "comma_position" => {
                    style.comma_position = choice(
                        key,
                        value,
                        &[
                            ("trailing", CommaPosition::Trailing),
                            ("leading", CommaPosition::Leading),
                        ],
                    )?;
                }
                "boolean_operator_position" => {
                    style.boolean_operator_position = choice(
                        key,
                        value,
                        &[
                            ("leading", OperatorPosition::Leading),
                            ("trailing", OperatorPosition::Trailing),
                        ],
                    )?;
                }
                "align_aliases" => style.align_aliases = boolean(key, value)?,
                "align_set_equals" => style.align_set_equals = boolean(key, value)?,
                "wrap" => {
                    let Value::Table(wrap) = value else {
                        return Err(invalid(key, "a table", value));
                    };
                    for (k, v) in wrap {
                        let full = format!("wrap.{k}");
                        let target = match k.as_str() {
                            "select_list" => &mut style.select_list,
                            "where" => &mut style.where_clause,
                            "join" => &mut style.join,
                            "values" => &mut style.values,
                            _ => return Err(StyleError::UnknownKey(full)),
                        };
                        *target = choice(
                            &full,
                            v,
                            &[
                                ("always", Wrap::Always),
                                ("auto", Wrap::Auto),
                                ("never", Wrap::Never),
                            ],
                        )?;
                    }
                }
                _ => return Err(StyleError::UnknownKey(key.clone())),
            }
        }
        Ok(style)
    }
}

fn invalid(key: &str, expected: &str, got: &Value) -> StyleError {
    StyleError::Invalid {
        key: key.to_owned(),
        expected: expected.to_owned(),
        got: got.to_string(),
    }
}

fn case(key: &str, value: &Value) -> Result<Case, StyleError> {
    choice(
        key,
        value,
        &[
            ("upper", Case::Upper),
            ("lower", Case::Lower),
            ("preserve", Case::Preserve),
        ],
    )
}

fn choice<T: Copy>(key: &str, value: &Value, options: &[(&str, T)]) -> Result<T, StyleError> {
    value
        .as_str()
        .and_then(|s| options.iter().find(|(name, _)| *name == s).map(|(_, v)| *v))
        .ok_or_else(|| {
            let names: Vec<&str> = options.iter().map(|(n, _)| *n).collect();
            invalid(key, &format!("one of {}", names.join(", ")), value)
        })
}

fn number(key: &str, value: &Value, min: usize, max: usize) -> Result<usize, StyleError> {
    value
        .as_integer()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| invalid(key, &format!("a number from {min} to {max}"), value))
}

fn boolean(key: &str, value: &Value) -> Result<bool, StyleError> {
    value
        .as_bool()
        .ok_or_else(|| invalid(key, "true or false", value))
}

/// `code-style.toml` as a layer (CU-7): the raw keys, so a later layer overrides key by key and
/// the nested `[wrap]` table merges too. [`StyleLayer::style`] reads the result strictly.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StyleLayer(toml::Table);

impl crate::layers::Layer for StyleLayer {
    fn parse(text: &str) -> Result<Self, String> {
        // Strict: a typo is an error, not silently ignored.
        FormatStyle::from_toml(text).map_err(|e| format!("code-style.toml was not used: {e}"))?;
        text.parse::<toml::Table>()
            .map(StyleLayer)
            .map_err(|e| format!("code-style.toml was not used: {e}"))
    }

    fn overlay(&mut self, upper: Self) {
        fn merge(into: &mut toml::Table, from: toml::Table) {
            for (k, v) in from {
                match (into.get_mut(&k), v) {
                    (Some(Value::Table(a)), Value::Table(b)) => merge(a, b),
                    (_, v) => {
                        into.insert(k, v);
                    }
                }
            }
        }
        merge(&mut self.0, upper.0);
    }
}

impl StyleLayer {
    pub fn style(&self) -> FormatStyle {
        FormatStyle::from_toml(&self.0.to_string()).unwrap_or_default()
    }
}
