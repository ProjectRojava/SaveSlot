# Type mapping between engines

When data moves between engines (copying a table to another connection, or creating a table for an import), each column gets the target type below. `≈` marks a type that loads the values but may change something: precision, formatting, a check the target type lacks, or the type itself, stored as text. You can always choose a different type for a column.

Types are matched by name as each engine spells them, with or without modifiers (`varchar(20)`, `DECIMAL(10,2)`, `text[]`). Enums, domains and extension types (`my_enum`, `geometry`) become text unless you choose a type. SQLite columns with an unknown declared type follow SQLite's affinity rules.

This table is generated from `saveslot-core::type_map` and checked by its tests ([ADR-049](decisions/ADR-049-transfer-pipeline.md)).

<!-- generated:start -->

### From PostgreSQL

| Source type | PostgreSQL | CockroachDB | SQLite |
|---|---|---|---|
| `boolean` | `boolean` | `bool` | `boolean` ≈ |
| `smallint` | `smallint` | `int2` | `integer` |
| `integer` | `integer` | `int4` | `integer` |
| `bigint` | `bigint` | `int8` | `integer` |
| `numeric` | `numeric` | `decimal` | `numeric` ≈ |
| `numeric(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ |
| `real` | `real` | `float4` | `real` |
| `double precision` | `double precision` | `float8` | `real` |
| `text` | `text` | `string` | `text` |
| `character varying(20)` | `varchar(20)` | `varchar(20)` | `text` |
| `character(3)` | `char(3)` | `char(3)` | `text` |
| `bytea` | `bytea` | `bytes` | `blob` |
| `uuid` | `uuid` | `uuid` | `text` ≈ |
| `date` | `date` | `date` | `date` ≈ |
| `time without time zone` | `time` | `time` | `text` ≈ |
| `time with time zone` | `timetz` | `timetz` | `text` ≈ |
| `timestamp without time zone` | `timestamp` | `timestamp` | `datetime` ≈ |
| `timestamp with time zone` | `timestamptz` | `timestamptz` | `text` ≈ |
| `interval` | `interval` | `interval` | `text` ≈ |
| `json` | `json` | `jsonb` ≈ | `text` ≈ |
| `jsonb` | `jsonb` | `jsonb` | `text` ≈ |
| `inet` | `inet` | `inet` | `text` ≈ |
| `cidr` | `cidr` | `inet` ≈ | `text` ≈ |
| `integer[]` | `integer[]` | `int4[]` | `text` ≈ |
| `text[]` | `text[]` | `string[]` | `text` ≈ |
| `_int4` | `integer[]` | `int4[]` | `text` ≈ |
| `my_enum` | `text` ≈ | `string` ≈ | `text` ≈ |
| `geometry` | `text` ≈ | `string` ≈ | `text` ≈ |

### From CockroachDB

| Source type | PostgreSQL | CockroachDB | SQLite |
|---|---|---|---|
| `BOOL` | `boolean` | `bool` | `boolean` ≈ |
| `INT2` | `smallint` | `int2` | `integer` |
| `INT4` | `integer` | `int4` | `integer` |
| `INT8` | `bigint` | `int8` | `integer` |
| `INT` | `bigint` | `int8` | `integer` |
| `DECIMAL` | `numeric` | `decimal` | `numeric` ≈ |
| `DECIMAL(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ |
| `FLOAT4` | `real` | `float4` | `real` |
| `FLOAT8` | `double precision` | `float8` | `real` |
| `STRING` | `text` | `string` | `text` |
| `STRING(20)` | `varchar(20)` | `varchar(20)` | `text` |
| `VARCHAR(20)` | `varchar(20)` | `varchar(20)` | `text` |
| `CHAR(3)` | `char(3)` | `char(3)` | `text` |
| `BYTES` | `bytea` | `bytes` | `blob` |
| `UUID` | `uuid` | `uuid` | `text` ≈ |
| `DATE` | `date` | `date` | `date` ≈ |
| `TIME` | `time` | `time` | `text` ≈ |
| `TIMETZ` | `timetz` | `timetz` | `text` ≈ |
| `TIMESTAMP` | `timestamp` | `timestamp` | `datetime` ≈ |
| `TIMESTAMPTZ` | `timestamptz` | `timestamptz` | `text` ≈ |
| `INTERVAL` | `interval` | `interval` | `text` ≈ |
| `JSONB` | `jsonb` | `jsonb` | `text` ≈ |
| `INET` | `inet` | `inet` | `text` ≈ |
| `INT8[]` | `bigint[]` | `int8[]` | `text` ≈ |
| `STRING[]` | `text[]` | `string[]` | `text` ≈ |
| `my_enum` | `text` ≈ | `string` ≈ | `text` ≈ |

### From SQLite

| Source type | PostgreSQL | CockroachDB | SQLite |
|---|---|---|---|
| `INTEGER` | `bigint` | `int8` | `INTEGER` |
| `INT` | `bigint` | `int8` | `INT` |
| `BIGINT` | `bigint` | `int8` | `BIGINT` |
| `REAL` | `double precision` | `float8` | `REAL` |
| `DOUBLE` | `double precision` | `float8` | `DOUBLE` |
| `NUMERIC` | `numeric` | `decimal` | `NUMERIC` |
| `DECIMAL(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `DECIMAL(10,2)` |
| `TEXT` | `text` | `string` | `TEXT` |
| `VARCHAR(255)` | `varchar(255)` | `varchar(255)` | `VARCHAR(255)` |
| `BLOB` | `bytea` | `bytes` | `BLOB` |
| (no type) | `text` ≈ | `string` ≈ | (no type) |
| `BOOLEAN` | `boolean` | `bool` | `BOOLEAN` |
| `DATE` | `date` | `date` | `DATE` |
| `DATETIME` | `timestamp` | `timestamp` | `DATETIME` |
| `TIMESTAMP` | `timestamp` | `timestamp` | `TIMESTAMP` |
| `JSON` | `json` | `jsonb` ≈ | `JSON` |
| `UUID` | `uuid` | `uuid` | `UUID` |

<!-- generated:end -->
