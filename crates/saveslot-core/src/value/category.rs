//! Which parser a column's text goes through, from the type the server reported.

use crate::{Affinity, ColumnMeta, Dialect, EngineKind};

/// The parser for one (element) value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scalar {
    Bool,
    Int,
    Numeric,
    /// `real`: printed with single-precision digits.
    Float32,
    Float64,
    Text,
    Bytes,
    Uuid,
    Date,
    Time,
    TimeTz,
    Timestamp,
    TimestampTz,
    Interval,
    Json,
    Inet,
    /// `cidr`: like `inet`, but the server always prints the prefix length.
    Cidr,
    Geometry,
    /// Unknown or extension type: the text is kept as is.
    Other,
}

#[cfg(test)]
impl Scalar {
    pub(crate) const ALL: [Scalar; 19] = [
        Scalar::Bool,
        Scalar::Int,
        Scalar::Numeric,
        Scalar::Float32,
        Scalar::Float64,
        Scalar::Text,
        Scalar::Bytes,
        Scalar::Uuid,
        Scalar::Date,
        Scalar::Time,
        Scalar::TimeTz,
        Scalar::Timestamp,
        Scalar::TimestampTz,
        Scalar::Interval,
        Scalar::Json,
        Scalar::Inet,
        Scalar::Cidr,
        Scalar::Geometry,
        Scalar::Other,
    ];
}

/// A column's parser: a scalar, an array of scalars (any number of dimensions) or a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeCategory {
    Scalar(Scalar),
    Array(Scalar),
    Range(Scalar),
}

impl TypeCategory {
    /// The category of a result column. PostgreSQL and CockroachDB report PostgreSQL type OIDs for
    /// built-in types (domains arrive as their base type); extension types such as PostGIS
    /// `geometry` have no fixed OID and are recognised by name. SQLite reports the declared type,
    /// which only gives an affinity: its cells may still hold any storage class, which then parse to
    /// [`Value::Other`](super::Value::Other).
    pub fn of_column(dialect: &dyn Dialect, column: &ColumnMeta) -> Self {
        if dialect.engine() == EngineKind::Sqlite {
            return column
                .type_name
                .as_deref()
                .map_or(TypeCategory::Scalar(Scalar::Other), sqlite_category);
        }
        if matches!(dialect.engine(), EngineKind::MySql | EngineKind::MariaDb) {
            return column
                .type_name
                .as_deref()
                .map_or(TypeCategory::Scalar(Scalar::Other), mysql_category);
        }
        if dialect.engine() == EngineKind::DuckDb {
            return column
                .type_name
                .as_deref()
                .map_or(TypeCategory::Scalar(Scalar::Other), duckdb_category);
        }
        of_oid(column.type_oid)
            .or_else(|| column.type_name.as_deref().and_then(of_name))
            .unwrap_or(TypeCategory::Scalar(Scalar::Other))
    }

    /// The parser for elements (arrays, ranges) or the value itself (scalars).
    pub fn scalar(self) -> Scalar {
        match self {
            TypeCategory::Scalar(s) | TypeCategory::Array(s) | TypeCategory::Range(s) => s,
        }
    }
}

/// MySQL and MariaDB have no type oids: the type is the name, either the column type
/// (`int unsigned`, `varchar(40)`, `enum('a','b')`) or the wire type (`bigint unsigned`, `blob`).
/// Everything the text of which is not worth a parser (`year`, `bit`, `enum`, `set`, spatial)
/// is text or an integer; zero dates fail their parser and stay text.
fn mysql_category(type_name: &str) -> TypeCategory {
    let base = type_name
        .trim()
        .split(|c: char| c == '(' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    TypeCategory::Scalar(match base.as_str() {
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "year" | "bit" => {
            Scalar::Int
        }
        "decimal" | "numeric" | "dec" | "fixed" => Scalar::Numeric,
        // A FLOAT is read as a double (see `Dialect::select_expr`).
        "float" | "double" | "real" => Scalar::Float64,
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "set"
        | "string" | "var_string" => Scalar::Text,
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => Scalar::Bytes,
        "date" => Scalar::Date,
        "time" => Scalar::Time,
        "datetime" | "timestamp" => Scalar::Timestamp,
        "json" => Scalar::Json,
        _ => Scalar::Other,
    })
}

fn sqlite_category(declared: &str) -> TypeCategory {
    TypeCategory::Scalar(match Affinity::of(declared) {
        Affinity::Integer => Scalar::Int,
        Affinity::Real => Scalar::Float64,
        Affinity::Text => Scalar::Text,
        // An empty declared type also has BLOB affinity, but says nothing about the values.
        Affinity::Blob if declared.trim().is_empty() => Scalar::Other,
        Affinity::Blob => Scalar::Bytes,
        Affinity::Numeric => Scalar::Numeric,
    })
}

/// DuckDB writes a column's type in one way (`DECIMAL(38,10)`, `TIMESTAMP WITH TIME ZONE`), so
/// the whole name decides. Nested types stay text: DuckDB's lists are not PostgreSQL's arrays.
/// So do the nanosecond types, which hold more digits than the parsers keep.
fn duckdb_category(type_name: &str) -> TypeCategory {
    let decimal = type_name.starts_with("DECIMAL(") && type_name.ends_with(')');
    TypeCategory::Scalar(match type_name {
        "BOOLEAN" => Scalar::Bool,
        "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "UTINYINT" | "USMALLINT" | "UINTEGER" => {
            Scalar::Int
        }
        // Wider than an `i64`: read as exact decimals, or kept as text beyond those.
        "UBIGINT" | "HUGEINT" | "UHUGEINT" | "BIGNUM" => Scalar::Numeric,
        _ if decimal => Scalar::Numeric,
        "FLOAT" => Scalar::Float32,
        "DOUBLE" => Scalar::Float64,
        "VARCHAR" => Scalar::Text,
        "BLOB" => Scalar::Bytes,
        "UUID" => Scalar::Uuid,
        "JSON" => Scalar::Json,
        "INTERVAL" => Scalar::Interval,
        "DATE" => Scalar::Date,
        "TIME" => Scalar::Time,
        "TIME WITH TIME ZONE" => Scalar::TimeTz,
        "TIMESTAMP" | "TIMESTAMP_S" | "TIMESTAMP_MS" => Scalar::Timestamp,
        "TIMESTAMP WITH TIME ZONE" => Scalar::TimestampTz,
        _ => Scalar::Other,
    })
}

fn of_oid(oid: u32) -> Option<TypeCategory> {
    use Scalar::*;
    use TypeCategory::{Array as A, Range as R, Scalar as S};
    Some(match oid {
        16 => S(Bool),
        20 | 21 | 23 | 26 => S(Int),
        1700 => S(Numeric),
        700 => S(Float32),
        701 => S(Float64),
        18 | 19 | 25 | 1042 | 1043 => S(Text),
        17 => S(Bytes),
        2950 => S(Uuid),
        1082 => S(Date),
        1083 => S(Time),
        1266 => S(TimeTz),
        1114 => S(Timestamp),
        1184 => S(TimestampTz),
        1186 => S(Interval),
        114 | 3802 => S(Json),
        869 => S(Inet),
        650 => S(Cidr),
        1000 => A(Bool),
        1005 | 1007 | 1016 | 1028 => A(Int),
        1231 => A(Numeric),
        1021 => A(Float32),
        1022 => A(Float64),
        1002 | 1003 | 1009 | 1014 | 1015 => A(Text),
        1001 => A(Bytes),
        2951 => A(Uuid),
        1182 => A(Date),
        1183 => A(Time),
        1270 => A(TimeTz),
        1115 => A(Timestamp),
        1185 => A(TimestampTz),
        1187 => A(Interval),
        199 | 3807 => A(Json),
        1041 => A(Inet),
        651 => A(Cidr),
        3904 | 3926 => R(Int),
        3906 => R(Numeric),
        3908 => R(Timestamp),
        3910 => R(TimestampTz),
        3912 => R(Date),
        _ => return None,
    })
}

fn of_name(name: &str) -> Option<TypeCategory> {
    match name.to_ascii_lowercase().as_str() {
        "geometry" | "geography" => Some(TypeCategory::Scalar(Scalar::Geometry)),
        "_geometry" | "_geography" => Some(TypeCategory::Array(Scalar::Geometry)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect_for;

    fn col(oid: u32, name: Option<&str>) -> ColumnMeta {
        ColumnMeta {
            name: "c".into(),
            type_oid: oid,
            type_name: name.map(str::to_owned),
            origin: None,
        }
    }

    #[test]
    fn built_in_oids_pick_their_parser_on_both_wire_engines() {
        for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
            let d = dialect_for(engine);
            let of = |oid| TypeCategory::of_column(d, &col(oid, None));
            assert_eq!(of(1700), TypeCategory::Scalar(Scalar::Numeric));
            assert_eq!(of(1184), TypeCategory::Scalar(Scalar::TimestampTz));
            assert_eq!(of(1007), TypeCategory::Array(Scalar::Int));
            assert_eq!(of(3906), TypeCategory::Range(Scalar::Numeric));
            assert_eq!(of(123_456), TypeCategory::Scalar(Scalar::Other));
        }
    }

    #[test]
    fn extension_types_are_recognised_by_name() {
        let d = dialect_for(EngineKind::Postgres);
        assert_eq!(
            TypeCategory::of_column(d, &col(90_000, Some("geometry"))),
            TypeCategory::Scalar(Scalar::Geometry)
        );
        assert_eq!(
            TypeCategory::of_column(d, &col(90_001, Some("my_enum"))),
            TypeCategory::Scalar(Scalar::Other)
        );
    }

    #[test]
    fn mysql_columns_are_categorised_by_name_whether_column_type_or_wire_type() {
        let d = dialect_for(EngineKind::MySql);
        let of = |name: &str| TypeCategory::of_column(d, &col(0, Some(name))).scalar();
        assert_eq!(of("int unsigned"), Scalar::Int);
        assert_eq!(of("bigint unsigned"), Scalar::Int);
        assert_eq!(of("tinyint(1)"), Scalar::Int);
        assert_eq!(of("decimal(65,30)"), Scalar::Numeric);
        assert_eq!(of("float"), Scalar::Float64);
        assert_eq!(of("varchar(40)"), Scalar::Text);
        assert_eq!(of("enum('a','b')"), Scalar::Text);
        assert_eq!(of("longblob"), Scalar::Bytes);
        assert_eq!(of("datetime(6)"), Scalar::Timestamp);
        assert_eq!(of("json"), Scalar::Json);
        assert_eq!(of("point"), Scalar::Other);
        assert_eq!(
            TypeCategory::of_column(dialect_for(EngineKind::MariaDb), &col(0, None)).scalar(),
            Scalar::Other
        );
    }

    #[test]
    fn sqlite_columns_follow_the_declared_affinity() {
        let d = dialect_for(EngineKind::Sqlite);
        let of = |name: Option<&str>| TypeCategory::of_column(d, &col(0, name));
        assert_eq!(of(Some("BIGINT")), TypeCategory::Scalar(Scalar::Int));
        assert_eq!(of(Some("DOUBLE")), TypeCategory::Scalar(Scalar::Float64));
        assert_eq!(of(Some("VARCHAR(20)")), TypeCategory::Scalar(Scalar::Text));
        assert_eq!(of(Some("BLOB")), TypeCategory::Scalar(Scalar::Bytes));
        assert_eq!(
            of(Some("DECIMAL(10,2)")),
            TypeCategory::Scalar(Scalar::Numeric)
        );
        assert_eq!(of(None), TypeCategory::Scalar(Scalar::Other));
    }

    #[test]
    fn duckdb_columns_are_categorised_by_their_whole_type_name() {
        use Scalar::*;
        let d = dialect_for(EngineKind::DuckDb);
        let of = |name: &str| TypeCategory::of_column(d, &col(0, Some(name)));
        for (name, scalar) in [
            ("BOOLEAN", Bool),
            ("TINYINT", Int),
            ("SMALLINT", Int),
            ("INTEGER", Int),
            ("BIGINT", Int),
            ("UTINYINT", Int),
            ("USMALLINT", Int),
            ("UINTEGER", Int),
            ("UBIGINT", Numeric),
            ("HUGEINT", Numeric),
            ("UHUGEINT", Numeric),
            ("BIGNUM", Numeric),
            ("DECIMAL(38,10)", Numeric),
            ("FLOAT", Float32),
            ("DOUBLE", Float64),
            ("VARCHAR", Text),
            ("BLOB", Bytes),
            ("UUID", Uuid),
            ("JSON", Json),
            ("INTERVAL", Interval),
            ("DATE", Date),
            ("TIME", Time),
            ("TIME WITH TIME ZONE", TimeTz),
            ("TIMESTAMP", Timestamp),
            ("TIMESTAMP_S", Timestamp),
            ("TIMESTAMP_MS", Timestamp),
            ("TIMESTAMP WITH TIME ZONE", TimestampTz),
        ] {
            assert_eq!(of(name), TypeCategory::Scalar(scalar), "{name}");
        }
        // Nested types keep their text: DuckDB's lists are not PostgreSQL's arrays. The
        // nanosecond types hold more digits than the parsers keep.
        for name in [
            "INTEGER[]",
            "DECIMAL(4,1)[]",
            "DECIMAL(4,1)[3]",
            "VARCHAR[3]",
            "STRUCT(a INTEGER)",
            "MAP(VARCHAR, INTEGER)",
            "UNION(a INTEGER, b VARCHAR)",
            "ENUM('a')",
            "BIT",
            "TIMESTAMP_NS",
            "TIME_NS",
            "VARIANT",
        ] {
            assert_eq!(of(name), TypeCategory::Scalar(Other), "{name}");
        }
    }
}
