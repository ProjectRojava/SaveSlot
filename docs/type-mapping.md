# Type mapping between engines

When data moves between engines (copying a table to another connection, or creating a table for an import), each column gets the target type below. `≈` marks a type that loads the values but may change something: precision, formatting, a check the target type lacks, or the type itself, stored as text. You can always choose a different type for a column.

Types are matched by name as each engine spells them, with or without modifiers (`varchar(20)`, `DECIMAL(10,2)`, `int unsigned`, `text[]`). Enums, domains and extension types (`my_enum`, PostGIS `geometry`) become text unless you choose a type. Between MySQL and MariaDB a type keeps its spelling, except the types only MariaDB has. SQLite columns with an unknown declared type follow SQLite's affinity rules.

This table is generated from `saveslot-core::type_map` and checked by its tests ([ADR-049](decisions/ADR-049-transfer-pipeline.md)).

<!-- generated:start -->

### From MySQL

| Source type | PostgreSQL | CockroachDB | SQLite | MySQL | MariaDB |
|---|---|---|---|---|---|
| `tinyint(1)` | `smallint` | `int2` | `integer` | `tinyint(1)` | `tinyint(1)` |
| `tinyint unsigned` | `smallint` | `int2` | `integer` | `tinyint unsigned` | `tinyint unsigned` |
| `smallint` | `smallint` | `int2` | `integer` | `smallint` | `smallint` |
| `mediumint` | `integer` | `int4` | `integer` | `mediumint` | `mediumint` |
| `int` | `integer` | `int4` | `integer` | `int` | `int` |
| `int unsigned` | `bigint` | `int8` | `integer` | `int unsigned` | `int unsigned` |
| `bigint` | `bigint` | `int8` | `integer` | `bigint` | `bigint` |
| `bigint unsigned` | `numeric(20,0)` | `decimal(20,0)` | `numeric` ≈ | `bigint unsigned` | `bigint unsigned` |
| `decimal(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ | `decimal(10,2)` | `decimal(10,2)` |
| `float` | `real` | `float4` | `real` | `float` | `float` |
| `double` | `double precision` | `float8` | `real` | `double` | `double` |
| `varchar(20)` | `varchar(20)` | `varchar(20)` | `text` | `varchar(20)` | `varchar(20)` |
| `char(3)` | `char(3)` | `char(3)` | `text` | `char(3)` | `char(3)` |
| `text` | `text` | `string` | `text` | `text` | `text` |
| `longtext` | `text` | `string` | `text` | `longtext` | `longtext` |
| `varbinary(16)` | `bytea` | `bytes` | `blob` | `varbinary(16)` | `varbinary(16)` |
| `blob` | `bytea` | `bytes` | `blob` | `blob` | `blob` |
| `date` | `date` | `date` | `date` ≈ | `date` | `date` |
| `time` | `time` | `time` | `text` ≈ | `time` | `time` |
| `datetime(6)` | `timestamp` | `timestamp` | `datetime` ≈ | `datetime(6)` | `datetime(6)` |
| `timestamp` | `timestamptz` | `timestamptz` | `text` ≈ | `timestamp` | `timestamp` |
| `year` | `smallint` ≈ | `int2` ≈ | `integer` ≈ | `year` | `year` |
| `bit(8)` | `numeric(20,0)` ≈ | `decimal(20,0)` ≈ | `numeric` ≈ | `bit(8)` | `bit(8)` |
| `json` | `json` | `jsonb` ≈ | `text` ≈ | `json` | `json` |
| `enum('a','b')` | `text` ≈ | `string` ≈ | `text` ≈ | `enum('a','b')` | `enum('a','b')` |
| `set('a','b')` | `text` ≈ | `string` ≈ | `text` ≈ | `set('a','b')` | `set('a','b')` |
| `geometry` | `bytea` ≈ | `bytes` ≈ | `blob` ≈ | `geometry` | `geometry` |

### From MariaDB

| Source type | PostgreSQL | CockroachDB | SQLite | MySQL | MariaDB |
|---|---|---|---|---|---|
| `tinyint(1)` | `smallint` | `int2` | `integer` | `tinyint(1)` | `tinyint(1)` |
| `tinyint unsigned` | `smallint` | `int2` | `integer` | `tinyint unsigned` | `tinyint unsigned` |
| `smallint` | `smallint` | `int2` | `integer` | `smallint` | `smallint` |
| `mediumint` | `integer` | `int4` | `integer` | `mediumint` | `mediumint` |
| `int` | `integer` | `int4` | `integer` | `int` | `int` |
| `int unsigned` | `bigint` | `int8` | `integer` | `int unsigned` | `int unsigned` |
| `bigint` | `bigint` | `int8` | `integer` | `bigint` | `bigint` |
| `bigint unsigned` | `numeric(20,0)` | `decimal(20,0)` | `numeric` ≈ | `bigint unsigned` | `bigint unsigned` |
| `decimal(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ | `decimal(10,2)` | `decimal(10,2)` |
| `float` | `real` | `float4` | `real` | `float` | `float` |
| `double` | `double precision` | `float8` | `real` | `double` | `double` |
| `varchar(20)` | `varchar(20)` | `varchar(20)` | `text` | `varchar(20)` | `varchar(20)` |
| `char(3)` | `char(3)` | `char(3)` | `text` | `char(3)` | `char(3)` |
| `text` | `text` | `string` | `text` | `text` | `text` |
| `longtext` | `text` | `string` | `text` | `longtext` | `longtext` |
| `varbinary(16)` | `bytea` | `bytes` | `blob` | `varbinary(16)` | `varbinary(16)` |
| `blob` | `bytea` | `bytes` | `blob` | `blob` | `blob` |
| `date` | `date` | `date` | `date` ≈ | `date` | `date` |
| `time` | `time` | `time` | `text` ≈ | `time` | `time` |
| `datetime(6)` | `timestamp` | `timestamp` | `datetime` ≈ | `datetime(6)` | `datetime(6)` |
| `timestamp` | `timestamptz` | `timestamptz` | `text` ≈ | `timestamp` | `timestamp` |
| `year` | `smallint` ≈ | `int2` ≈ | `integer` ≈ | `year` | `year` |
| `bit(8)` | `numeric(20,0)` ≈ | `decimal(20,0)` ≈ | `numeric` ≈ | `bit(8)` | `bit(8)` |
| `json` | `json` | `jsonb` ≈ | `text` ≈ | `json` | `json` |
| `enum('a','b')` | `text` ≈ | `string` ≈ | `text` ≈ | `enum('a','b')` | `enum('a','b')` |
| `set('a','b')` | `text` ≈ | `string` ≈ | `text` ≈ | `set('a','b')` | `set('a','b')` |
| `geometry` | `bytea` ≈ | `bytes` ≈ | `blob` ≈ | `geometry` | `geometry` |

### From PostgreSQL

| Source type | PostgreSQL | CockroachDB | SQLite | MySQL | MariaDB |
|---|---|---|---|---|---|
| `boolean` | `boolean` | `bool` | `boolean` ≈ | `tinyint(1)` | `tinyint(1)` |
| `smallint` | `smallint` | `int2` | `integer` | `smallint` | `smallint` |
| `integer` | `integer` | `int4` | `integer` | `int` | `int` |
| `bigint` | `bigint` | `int8` | `integer` | `bigint` | `bigint` |
| `numeric` | `numeric` | `decimal` | `numeric` ≈ | `decimal(65,30)` ≈ | `decimal(65,30)` ≈ |
| `numeric(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ | `decimal(10,2)` | `decimal(10,2)` |
| `real` | `real` | `float4` | `real` | `float` | `float` |
| `double precision` | `double precision` | `float8` | `real` | `double` | `double` |
| `text` | `text` | `string` | `text` | `longtext` | `longtext` |
| `character varying(20)` | `varchar(20)` | `varchar(20)` | `text` | `varchar(20)` | `varchar(20)` |
| `character(3)` | `char(3)` | `char(3)` | `text` | `char(3)` | `char(3)` |
| `bytea` | `bytea` | `bytes` | `blob` | `longblob` | `longblob` |
| `uuid` | `uuid` | `uuid` | `text` ≈ | `char(36)` ≈ | `uuid` |
| `date` | `date` | `date` | `date` ≈ | `date` | `date` |
| `time without time zone` | `time` | `time` | `text` ≈ | `time(6)` | `time(6)` |
| `time with time zone` | `timetz` | `timetz` | `text` ≈ | `varchar(32)` ≈ | `varchar(32)` ≈ |
| `timestamp without time zone` | `timestamp` | `timestamp` | `datetime` ≈ | `datetime(6)` | `datetime(6)` |
| `timestamp with time zone` | `timestamptz` | `timestamptz` | `text` ≈ | `datetime(6)` ≈ | `datetime(6)` ≈ |
| `interval` | `interval` | `interval` | `text` ≈ | `varchar(64)` ≈ | `varchar(64)` ≈ |
| `json` | `json` | `jsonb` ≈ | `text` ≈ | `json` | `json` |
| `jsonb` | `jsonb` | `jsonb` | `text` ≈ | `json` ≈ | `json` ≈ |
| `inet` | `inet` | `inet` | `text` ≈ | `varchar(43)` ≈ | `varchar(43)` ≈ |
| `cidr` | `cidr` | `inet` ≈ | `text` ≈ | `varchar(43)` ≈ | `varchar(43)` ≈ |
| `integer[]` | `integer[]` | `int4[]` | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `text[]` | `text[]` | `string[]` | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `_int4` | `integer[]` | `int4[]` | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `my_enum` | `text` ≈ | `string` ≈ | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `geometry` | `text` ≈ | `string` ≈ | `text` ≈ | `longtext` ≈ | `longtext` ≈ |

### From CockroachDB

| Source type | PostgreSQL | CockroachDB | SQLite | MySQL | MariaDB |
|---|---|---|---|---|---|
| `BOOL` | `boolean` | `bool` | `boolean` ≈ | `tinyint(1)` | `tinyint(1)` |
| `INT2` | `smallint` | `int2` | `integer` | `smallint` | `smallint` |
| `INT4` | `integer` | `int4` | `integer` | `int` | `int` |
| `INT8` | `bigint` | `int8` | `integer` | `bigint` | `bigint` |
| `INT` | `bigint` | `int8` | `integer` | `bigint` | `bigint` |
| `DECIMAL` | `numeric` | `decimal` | `numeric` ≈ | `decimal(65,30)` ≈ | `decimal(65,30)` ≈ |
| `DECIMAL(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `numeric` ≈ | `decimal(10,2)` | `decimal(10,2)` |
| `FLOAT4` | `real` | `float4` | `real` | `float` | `float` |
| `FLOAT8` | `double precision` | `float8` | `real` | `double` | `double` |
| `STRING` | `text` | `string` | `text` | `longtext` | `longtext` |
| `STRING(20)` | `varchar(20)` | `varchar(20)` | `text` | `varchar(20)` | `varchar(20)` |
| `VARCHAR(20)` | `varchar(20)` | `varchar(20)` | `text` | `varchar(20)` | `varchar(20)` |
| `CHAR(3)` | `char(3)` | `char(3)` | `text` | `char(3)` | `char(3)` |
| `BYTES` | `bytea` | `bytes` | `blob` | `longblob` | `longblob` |
| `UUID` | `uuid` | `uuid` | `text` ≈ | `char(36)` ≈ | `uuid` |
| `DATE` | `date` | `date` | `date` ≈ | `date` | `date` |
| `TIME` | `time` | `time` | `text` ≈ | `time(6)` | `time(6)` |
| `TIMETZ` | `timetz` | `timetz` | `text` ≈ | `varchar(32)` ≈ | `varchar(32)` ≈ |
| `TIMESTAMP` | `timestamp` | `timestamp` | `datetime` ≈ | `datetime(6)` | `datetime(6)` |
| `TIMESTAMPTZ` | `timestamptz` | `timestamptz` | `text` ≈ | `datetime(6)` ≈ | `datetime(6)` ≈ |
| `INTERVAL` | `interval` | `interval` | `text` ≈ | `varchar(64)` ≈ | `varchar(64)` ≈ |
| `JSONB` | `jsonb` | `jsonb` | `text` ≈ | `json` ≈ | `json` ≈ |
| `INET` | `inet` | `inet` | `text` ≈ | `varchar(43)` ≈ | `varchar(43)` ≈ |
| `INT8[]` | `bigint[]` | `int8[]` | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `STRING[]` | `text[]` | `string[]` | `text` ≈ | `longtext` ≈ | `longtext` ≈ |
| `my_enum` | `text` ≈ | `string` ≈ | `text` ≈ | `longtext` ≈ | `longtext` ≈ |

### From SQLite

| Source type | PostgreSQL | CockroachDB | SQLite | MySQL | MariaDB |
|---|---|---|---|---|---|
| `INTEGER` | `bigint` | `int8` | `INTEGER` | `bigint` | `bigint` |
| `INT` | `bigint` | `int8` | `INT` | `bigint` | `bigint` |
| `BIGINT` | `bigint` | `int8` | `BIGINT` | `bigint` | `bigint` |
| `REAL` | `double precision` | `float8` | `REAL` | `double` | `double` |
| `DOUBLE` | `double precision` | `float8` | `DOUBLE` | `double` | `double` |
| `NUMERIC` | `numeric` | `decimal` | `NUMERIC` | `decimal(65,30)` ≈ | `decimal(65,30)` ≈ |
| `DECIMAL(10,2)` | `numeric(10,2)` | `decimal(10,2)` | `DECIMAL(10,2)` | `decimal(10,2)` | `decimal(10,2)` |
| `TEXT` | `text` | `string` | `TEXT` | `longtext` | `longtext` |
| `VARCHAR(255)` | `varchar(255)` | `varchar(255)` | `VARCHAR(255)` | `varchar(255)` | `varchar(255)` |
| `BLOB` | `bytea` | `bytes` | `BLOB` | `longblob` | `longblob` |
| (no type) | `text` ≈ | `string` ≈ | (no type) | `longtext` ≈ | `longtext` ≈ |
| `BOOLEAN` | `boolean` | `bool` | `BOOLEAN` | `tinyint(1)` | `tinyint(1)` |
| `DATE` | `date` | `date` | `DATE` | `date` | `date` |
| `DATETIME` | `timestamp` | `timestamp` | `DATETIME` | `datetime(6)` | `datetime(6)` |
| `TIMESTAMP` | `timestamp` | `timestamp` | `TIMESTAMP` | `datetime(6)` | `datetime(6)` |
| `JSON` | `json` | `jsonb` ≈ | `JSON` | `json` | `json` |
| `UUID` | `uuid` | `uuid` | `UUID` | `char(36)` ≈ | `uuid` |

<!-- generated:end -->
