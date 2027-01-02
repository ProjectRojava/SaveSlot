//! S28: does `value -> VARCHAR -> value` give the same value back, for every type?
use saveslot_spike_duckdb::*;

/// A small generator, so a run can be repeated.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
    fn text(&mut self) -> String {
        const PARTS: [&str; 24] = [
            "a", "B", "'", "\"", "\\", ",", "{", "}", "[", "]", "(", ")", ":", "=", " ", "\n",
            "\t", "NULL", "null", "é", "漢", "1", ";", "",
        ];
        (0..self.below(6))
            .map(|_| PARTS[self.below(24) as usize])
            .collect()
    }
    fn quoted(&mut self) -> String {
        if self.below(8) == 0 {
            "NULL".into()
        } else {
            format!("'{}'", self.text().replace('\'', "''"))
        }
    }
    fn list(&mut self) -> String {
        if self.below(10) == 0 {
            return "NULL".into();
        }
        let n = self.below(4);
        format!(
            "[{}]",
            (0..n).map(|_| self.quoted()).collect::<Vec<_>>().join(", ")
        )
    }
    fn map(&mut self) -> String {
        let n = self.below(4);
        // The index keeps the keys apart.
        let pairs: Vec<_> = (0..n)
            .map(|i| {
                format!(
                    "'{}{i}': {}",
                    self.text().replace('\'', "''"),
                    self.quoted()
                )
            })
            .collect();
        format!("MAP {{{}}}", pairs.join(", "))
    }
    fn double(&mut self) -> String {
        format!("'{:e}'::DOUBLE", f64::from_bits(self.below(u64::MAX)))
    }
}

fn main() {
    let c = memory();
    println!("DuckDB {}", c.version().unwrap());
    for (ty, value) in [
        ("BOOLEAN", "true"),
        ("TINYINT", "-128"),
        ("UTINYINT", "255"),
        ("SMALLINT", "-32768"),
        ("USMALLINT", "65535"),
        ("INTEGER", "-2147483648"),
        ("UINTEGER", "4294967295"),
        ("BIGINT", "-9223372036854775808"),
        ("UBIGINT", "18446744073709551615"),
        ("HUGEINT", "-170141183460469231731687303715884105728"),
        ("UHUGEINT", "340282366920938463463374607431768211455"),
        ("BIGNUM", "-123456789012345678901234567890123456789012345"),
        ("DECIMAL(38,10)", "1234567890123456789012345678.0123456789"),
        ("FLOAT", "3.4028235e38"),
        ("DOUBLE", "-0.0"),
        ("DOUBLE", "nan"),
        ("DOUBLE", "-inf"),
        ("DATE", "infinity"),
        ("DATE", "0044-03-15 (BC)"),
        ("TIME", "23:59:59.999999"),
        ("TIME_NS", "12:34:56.123456789"),
        ("TIMETZ", "12:34:56+05:30"),
        ("TIMESTAMP", "2026-01-31 12:34:56.123456"),
        ("TIMESTAMP", "-infinity"),
        ("TIMESTAMP_S", "2026-01-31 12:34:56"),
        ("TIMESTAMP_MS", "2026-01-31 12:34:56.123"),
        ("TIMESTAMP_NS", "2026-01-31 12:34:56.123456789"),
        ("TIMESTAMPTZ", "2026-01-31 12:34:56.123456+00"),
        ("INTERVAL", "-1 year 2 months -3 days 04:05:06.789"),
        ("ENUM('a', 'it''s')", "it''s"),
        ("BIT", "010101"),
        ("UUID", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
        ("JSON", "{\"a\": [1, null]}"),
        ("GEOMETRY", "POINT (1 2)"),
    ] {
        show(
            "one ",
            &c,
            &format!(
                "WITH a AS (SELECT '{value}'::{ty} x) SELECT x::VARCHAR, if(x::VARCHAR::{ty} IS NOT DISTINCT FROM x, 'same', 'DIFFERENT') FROM a"
            ),
        );
    }
    c.execute_batch("SET TimeZone = 'America/New_York'")
        .unwrap();
    show(
        "the repeated hour ",
        &c,
        "WITH a AS (SELECT unnest(['2026-11-01 05:30:00+00', '2026-11-01 06:30:00+00'])::TIMESTAMPTZ x) SELECT x::VARCHAR, if(x::VARCHAR::TIMESTAMPTZ = x, 'same', 'DIFFERENT') FROM a",
    );
    c.execute_batch("SET TimeZone = 'UTC'").unwrap();

    let mut r = Rng(0x5eed_1234_9876_4321);
    let n = 10_000;
    type Make = fn(&mut Rng) -> String;
    let kinds: [(&str, Make); 10] = [
        ("VARCHAR", |r| r.quoted()),
        ("VARCHAR[]", |r| r.list()),
        ("VARCHAR[2]", |r| {
            format!("[{}, {}]", r.quoted(), r.quoted())
        }),
        ("VARCHAR[][]", |r| format!("[{}, {}]", r.list(), r.list())),
        ("DOUBLE[]", |r| format!("[{}, {}]", r.double(), r.double())),
        ("STRUCT(a VARCHAR, \"b c\" VARCHAR)", |r| {
            format!("{{'a': {}, 'b c': {}}}", r.quoted(), r.quoted())
        }),
        ("MAP(VARCHAR, VARCHAR)", |r| r.map()),
        ("STRUCT(l VARCHAR[], m MAP(VARCHAR, VARCHAR))[]", |r| {
            format!("[{{'l': {}, 'm': {}}}]", r.list(), r.map())
        }),
        ("BLOB[]", |r| {
            format!("[encode({}), '\\x00\\xFF'::BLOB]", r.quoted())
        }),
        ("UNION(n INTEGER, s VARCHAR)", |r| {
            if r.below(2) == 0 {
                format!("union_value(n := {})", r.below(100))
            } else {
                format!("union_value(s := {})", r.quoted())
            }
        }),
    ];
    for (ty, make) in kinds {
        let mut bad_literals = 0;
        c.execute_batch(&format!("CREATE OR REPLACE TABLE t(x {ty})"))
            .unwrap();
        for _ in 0..n / 100 {
            let values: Vec<_> = (0..100).map(|_| format!("({})", make(&mut r))).collect();
            if let Err(e) = c.execute_batch(&format!("INSERT INTO t VALUES {}", values.join(", ")))
            {
                bad_literals += 1;
                if bad_literals == 1 {
                    println!("  literal refused: {}", e.to_string().replace('\n', " "));
                }
            }
        }
        let total = rows(&c, "SELECT count(*)::VARCHAR FROM t")
            .unwrap()
            .concat();
        let differ = rows(
            &c,
            &format!(
                "SELECT count(*)::VARCHAR FROM t WHERE TRY_CAST(x::VARCHAR AS {ty}) IS DISTINCT FROM x"
            ),
        );
        println!("many {ty}: {total} values, {differ:?} differ");
        show(
            "  such as ",
            &c,
            &format!(
                "SELECT x::VARCHAR, TRY_CAST(x::VARCHAR AS {ty})::VARCHAR FROM t WHERE TRY_CAST(x::VARCHAR AS {ty}) IS DISTINCT FROM x LIMIT 3"
            ),
        );
    }
    show(
        "union tags that change ",
        &c,
        "SELECT count(*)::VARCHAR FROM t WHERE union_tag(x::VARCHAR::UNION(n INTEGER, s VARCHAR)) IS DISTINCT FROM union_tag(x)",
    );
    show(
        "union in a list ",
        &c,
        "WITH a AS (SELECT [union_value(n := 1)::UNION(n INTEGER, s VARCHAR)] x) SELECT x::VARCHAR, union_tag(x[1])::VARCHAR, union_tag((x::VARCHAR::UNION(n INTEGER, s VARCHAR)[])[1])::VARCHAR FROM a",
    );
    c.execute_batch("CREATE TYPE named AS UNION(n INTEGER, s VARCHAR); CREATE TABLE uses_named(x named, y STRUCT(\"UNION\" INTEGER), z VARIANT)").unwrap();
    show(
        "named union in the catalog ",
        &c,
        "SELECT column_name, data_type FROM duckdb_columns() WHERE table_name = 'uses_named'",
    );
    show(
        "named union in a result ",
        &c,
        "DESCRIBE SELECT x FROM uses_named",
    );
    show(
        "variant ",
        &c,
        "WITH a AS (SELECT unnest([1::VARIANT, 'x'::VARIANT, [1, 2]::VARIANT]) x) SELECT x::VARCHAR, variant_typeof(x), variant_typeof(x::VARCHAR::VARIANT) FROM a",
    );
    show(
        "blob as hex ",
        &c,
        r"WITH a AS (SELECT '\x00\xFFab'::BLOB x) SELECT '\x' || lower(hex(x)), if(unhex(substr('\x' || lower(hex(x)), 3)) = x, 'same', 'DIFFERENT') FROM a",
    );
    show(
        "nulls ascending ",
        &c,
        "SELECT coalesce(x::VARCHAR, 'NULL') FROM (VALUES (1), (NULL), (2)) t(x) ORDER BY x",
    );
    show(
        "nulls descending ",
        &c,
        "SELECT coalesce(x::VARCHAR, 'NULL') FROM (VALUES (1), (NULL), (2)) t(x) ORDER BY x DESC",
    );
}
