//! Basic types: enough to rank completions and to name the columns of derived tables. An unknown
//! type is [`Ty::Unknown`], never an error.

/// The type category of an expression or column.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Unknown,
    Bool,
    Int,
    Float,
    Numeric,
    Text,
    Bytes,
    Date,
    Time,
    Timestamp,
    TimestampTz,
    Interval,
    Uuid,
    Json,
    Array(Box<Ty>),
    /// A type we have no category for (enums, composites, extension types), by lower-cased name.
    Other(String),
}

impl Ty {
    /// The category of a type as the engine or the script spells it (`integer`, `character
    /// varying(10)`, `int4[]`, `timestamp with time zone`, SQLite affinities).
    pub fn from_type_name(name: &str) -> Ty {
        Self::parse(name, true)
    }

    /// The category of a table column's type. Only SQLite goes by substrings: elsewhere
    /// `appointment_status` is an enum, not a kind of `int`.
    pub(crate) fn of_column(type_name: &str, dialect: saveslot_sql::Dialect) -> Ty {
        Self::parse(type_name, dialect == saveslot_sql::Dialect::Sqlite)
    }

    fn parse(name: &str, by_affinity: bool) -> Ty {
        let mut n = name.trim().to_ascii_lowercase();
        if let Some(inner) = n.strip_suffix("[]") {
            return Ty::Array(Box::new(Ty::parse(inner, by_affinity)));
        }
        if let Some(inner) = n.strip_suffix(" array") {
            return Ty::Array(Box::new(Ty::parse(inner, by_affinity)));
        }
        if let Some(open) = n.find('(') {
            // `varchar(10)`, `timestamp(3) with time zone`: drop the modifier, keep the rest.
            let close = n[open..].find(')').map_or(n.len(), |c| open + c + 1);
            n.replace_range(open..close, "");
        }
        let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
        let n = n.strip_prefix("pg_catalog.").unwrap_or(&n);
        let n = if by_affinity {
            n
        } else {
            // MySQL's number attributes.
            let n = n.strip_suffix(" zerofill").unwrap_or(n);
            n.strip_suffix(" unsigned").unwrap_or(n)
        };
        match n {
            "int" | "int2" | "int4" | "int8" | "integer" | "bigint" | "smallint" | "serial"
            | "bigserial" | "smallserial" | "serial2" | "serial4" | "serial8" | "oid"
            | "tinyint" | "mediumint" => Ty::Int,
            "float" | "float4" | "float8" | "real" | "double precision" | "double" => Ty::Float,
            "numeric" | "decimal" | "money" | "dec" => Ty::Numeric,
            "text" | "varchar" | "character varying" | "char" | "character" | "bpchar" | "name"
            | "citext" | "string" | "nvarchar" | "nchar" | "clob" | "tinytext" | "mediumtext"
            | "longtext" => Ty::Text,
            "bool" | "boolean" => Ty::Bool,
            "bytea" | "blob" | "bytes" => Ty::Bytes,
            "date" => Ty::Date,
            "time" | "timetz" | "time without time zone" | "time with time zone" => Ty::Time,
            "timestamp" | "timestamp without time zone" | "datetime" => Ty::Timestamp,
            "timestamptz" | "timestamp with time zone" => Ty::TimestampTz,
            "interval" => Ty::Interval,
            "uuid" => Ty::Uuid,
            "json" | "jsonb" => Ty::Json,
            "" => Ty::Unknown,
            other if !by_affinity => Ty::Other(other.to_owned()),
            other => {
                // SQLite declares anything; its affinity rules go by substrings.
                if other.contains("int") {
                    Ty::Int
                } else if other.contains("char") || other.contains("text") {
                    Ty::Text
                } else if other.contains("real") || other.contains("floa") || other.contains("doub")
                {
                    Ty::Float
                } else if other.contains("blob") {
                    Ty::Bytes
                } else {
                    Ty::Other(other.to_owned())
                }
            }
        }
    }

    /// A short name for menus and tooltips.
    pub fn name(&self) -> String {
        match self {
            Ty::Unknown => String::new(),
            Ty::Bool => "boolean".into(),
            Ty::Int => "integer".into(),
            Ty::Float => "float".into(),
            Ty::Numeric => "numeric".into(),
            Ty::Text => "text".into(),
            Ty::Bytes => "bytes".into(),
            Ty::Date => "date".into(),
            Ty::Time => "time".into(),
            Ty::Timestamp => "timestamp".into(),
            Ty::TimestampTz => "timestamptz".into(),
            Ty::Interval => "interval".into(),
            Ty::Uuid => "uuid".into(),
            Ty::Json => "json".into(),
            Ty::Array(t) => format!("{}[]", t.name()),
            Ty::Other(n) => n.clone(),
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Ty::Int | Ty::Float | Ty::Numeric)
    }

    pub fn is_temporal(&self) -> bool {
        matches!(self, Ty::Date | Ty::Time | Ty::Timestamp | Ty::TimestampTz)
    }

    /// Can a value of this type meet one of `other` in a comparison or assignment without a cast?
    /// Unknown meets everything.
    pub fn compatible(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => true,
            (a, b) if a == b => true,
            (a, b) if a.is_numeric() && b.is_numeric() => true,
            (a, b) if a.is_temporal() && b.is_temporal() => true,
            (Ty::Array(a), Ty::Array(b)) => a.compatible(b),
            // Text literals are untyped until used.
            (Ty::Text, _) | (_, Ty::Text) => true,
            _ => false,
        }
    }
}

/// The result type of a built-in function, by lower-cased name and argument types.
pub(crate) fn builtin_function(name: &str, args: &[Ty]) -> Option<Ty> {
    let first = args.first().cloned().unwrap_or(Ty::Unknown);
    Some(match name {
        "count" | "length" | "char_length" | "character_length" | "octet_length" | "bit_length"
        | "row_number" | "rank" | "dense_rank" | "ntile" | "strpos" | "position" | "ascii"
        | "array_length" | "cardinality" | "array_upper" | "array_lower" | "extract_int" => Ty::Int,
        "sum" => match first {
            Ty::Int => Ty::Numeric,
            other => other,
        },
        "avg" | "percent_rank" | "cume_dist" => Ty::Numeric,
        "min" | "max" | "abs" | "ceil" | "ceiling" | "floor" | "round" | "trunc" | "sign"
        | "coalesce" | "nullif" | "greatest" | "least" | "first_value" | "last_value" | "lag"
        | "lead" | "nth_value" | "any_value" => first,
        "sqrt" | "exp" | "ln" | "log" | "power" | "pow" | "sin" | "cos" | "tan" | "random"
        | "stddev" | "variance" | "stddev_pop" | "stddev_samp" | "var_pop" | "var_samp"
        | "extract" | "date_part" => Ty::Float,
        "lower" | "upper" | "initcap" | "trim" | "ltrim" | "rtrim" | "btrim" | "substr"
        | "substring" | "replace" | "concat" | "concat_ws" | "left" | "right" | "lpad" | "rpad"
        | "repeat" | "reverse" | "md5" | "to_char" | "format" | "string_agg" | "quote_ident"
        | "quote_literal" | "split_part" | "regexp_replace" | "translate" | "chr"
        | "current_schema" | "current_database" | "version" | "typeof" | "group_concat" => Ty::Text,
        "now"
        | "current_timestamp"
        | "statement_timestamp"
        | "clock_timestamp"
        | "transaction_timestamp"
        | "to_timestamp" => Ty::TimestampTz,
        "current_date" | "to_date" => Ty::Date,
        "date_trunc" => first,
        "gen_random_uuid" | "uuid_generate_v4" => Ty::Uuid,
        "bool_and" | "bool_or" | "every" | "exists" | "starts_with" => Ty::Bool,
        "array_agg" => Ty::Array(Box::new(first)),
        "json_agg" | "jsonb_agg" | "json_build_object" | "jsonb_build_object" | "to_json"
        | "to_jsonb" | "json_object" | "json_array" | "json_extract" | "jsonb_set" => Ty::Json,
        "iif" => args.get(1).cloned().unwrap_or(Ty::Unknown),
        _ => return None,
    })
}

/// The result type of `left op right`.
pub(crate) fn binary_operator(op: &str, left: &Ty, right: &Ty) -> Ty {
    match op.to_ascii_lowercase().as_str() {
        "and" | "or" | "=" | "<" | ">" | "<=" | ">=" | "<>" | "!=" | "~" | "~*" | "!~" | "!~*"
        | "~~" | "~~*" | "!~~" | "@>" | "<@" | "&&" | "?" | "?|" | "?&" | "@@" | "like"
        | "ilike" | "is" | "in" => Ty::Bool,
        "||" => match (left, right) {
            (Ty::Array(_), _) => left.clone(),
            (_, Ty::Array(_)) => right.clone(),
            (Ty::Json, Ty::Json) => Ty::Json,
            _ => Ty::Text,
        },
        "->" | "#>" => Ty::Json,
        "->>" | "#>>" => Ty::Text,
        "+" | "-" | "*" | "/" | "%" | "^" => arithmetic(op, left, right),
        _ => Ty::Unknown,
    }
}

fn arithmetic(op: &str, left: &Ty, right: &Ty) -> Ty {
    match (left, right) {
        (Ty::Unknown, _) | (_, Ty::Unknown) => Ty::Unknown,
        (a, b) if a.is_numeric() && b.is_numeric() => {
            if op == "^" || *a == Ty::Float || *b == Ty::Float {
                Ty::Float
            } else if *a == Ty::Numeric || *b == Ty::Numeric {
                Ty::Numeric
            } else {
                Ty::Int
            }
        }
        (Ty::Date, Ty::Int) | (Ty::Int, Ty::Date) => Ty::Date,
        (Ty::Date, Ty::Date) if op == "-" => Ty::Int,
        (a, b) if a.is_temporal() && *b == Ty::Interval => a.clone(),
        (Ty::Interval, b) if b.is_temporal() && op == "+" => b.clone(),
        (a, b) if a.is_temporal() && a == b && op == "-" => Ty::Interval,
        (Ty::Interval, Ty::Interval) => Ty::Interval,
        (Ty::Interval, b) | (b, Ty::Interval) if b.is_numeric() => Ty::Interval,
        _ => Ty::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_map_to_categories() {
        for (name, want) in [
            ("integer", Ty::Int),
            ("int8", Ty::Int),
            ("bigint", Ty::Int),
            ("character varying(10)", Ty::Text),
            ("VARCHAR(255)", Ty::Text),
            ("numeric(10, 2)", Ty::Numeric),
            ("double precision", Ty::Float),
            ("timestamp without time zone", Ty::Timestamp),
            ("timestamp(3) with time zone", Ty::TimestampTz),
            ("timestamptz", Ty::TimestampTz),
            ("jsonb", Ty::Json),
            ("text[]", Ty::Array(Box::new(Ty::Text))),
            ("int4 array", Ty::Array(Box::new(Ty::Int))),
            ("UNSIGNED BIG INT", Ty::Int),
            ("mood", Ty::Other("mood".into())),
            ("", Ty::Unknown),
        ] {
            assert_eq!(Ty::from_type_name(name), want, "{name}");
        }
    }

    #[test]
    fn compatibility_and_operators() {
        assert!(Ty::Int.compatible(&Ty::Numeric) && Ty::Unknown.compatible(&Ty::Uuid));
        assert!(Ty::Date.compatible(&Ty::Timestamp) && !Ty::Int.compatible(&Ty::Uuid));
        assert_eq!(binary_operator("+", &Ty::Int, &Ty::Numeric), Ty::Numeric);
        assert_eq!(binary_operator("*", &Ty::Int, &Ty::Float), Ty::Float);
        assert_eq!(
            binary_operator("-", &Ty::Timestamp, &Ty::Timestamp),
            Ty::Interval
        );
        assert_eq!(binary_operator("||", &Ty::Text, &Ty::Int), Ty::Text);
        assert_eq!(binary_operator("->>", &Ty::Json, &Ty::Text), Ty::Text);
        assert_eq!(binary_operator("=", &Ty::Int, &Ty::Int), Ty::Bool);
        assert_eq!(binary_operator("+", &Ty::Unknown, &Ty::Int), Ty::Unknown);
        assert_eq!(binary_operator("<->", &Ty::Int, &Ty::Int), Ty::Unknown);
    }

    #[test]
    fn builtin_functions() {
        assert_eq!(builtin_function("count", &[]), Some(Ty::Int));
        assert_eq!(builtin_function("sum", &[Ty::Int]), Some(Ty::Numeric));
        assert_eq!(builtin_function("max", &[Ty::Date]), Some(Ty::Date));
        assert_eq!(builtin_function("nosuch", &[]), None);
    }
}
