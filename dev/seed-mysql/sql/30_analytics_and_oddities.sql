-- A big partitioned table, tables that are awkward to edit, and every type.
USE analytics;

CREATE TABLE events (
  id BIGINT NOT NULL,
  happened_at DATETIME NOT NULL,
  kind VARCHAR(20) NOT NULL,
  customer_id INT NOT NULL,
  value DECIMAL(10, 2) NULL,
  payload JSON NOT NULL,
  PRIMARY KEY (id, happened_at),
  KEY events_kind (kind, happened_at)
)
PARTITION BY RANGE COLUMNS (happened_at) (
  PARTITION q1 VALUES LESS THAN ('2025-04-01'),
  PARTITION q2 VALUES LESS THAN ('2025-07-01'),
  PARTITION q3 VALUES LESS THAN ('2025-10-01'),
  PARTITION q4 VALUES LESS THAN (MAXVALUE)
);

INSERT INTO events (id, happened_at, kind, customer_id, value, payload)
SELECT i,
  TIMESTAMP('2025-01-01') + INTERVAL seed.r(i, 100, 31536000) SECOND,
  ELT(1 + seed.r(i, 101, 5), 'view', 'search', 'cart', 'checkout', 'purchase'),
  1 + seed.r(i, 102, 20000),
  IF(seed.r(i, 103, 4) = 0, NULL, seed.r(i, 104, 100000) / 100),
  JSON_OBJECT('device', ELT(1 + seed.r(i, 105, 3), 'phone', 'desktop', 'tablet'), 'ms', seed.r(i, 106, 5000))
FROM seed.n;

USE legacy;

CREATE TABLE import_log (
  line_no INT,
  message VARCHAR(200)
) COMMENT 'No key: rows cannot be edited';

CREATE TABLE country_codes (
  code CHAR(2) NOT NULL,
  name VARCHAR(60) NOT NULL,
  UNIQUE KEY country_code (code)
) COMMENT 'Only a unique key';

CREATE TABLE `Order` (
  `select` INT PRIMARY KEY,
  `from` VARCHAR(30),
  `two words` VARCHAR(30),
  `back``tick` VARCHAR(30),
  `ünïcode` VARCHAR(30)
) COMMENT 'Names that must be quoted';

CREATE TABLE counters (
  name VARCHAR(30) PRIMARY KEY,
  hits INT NOT NULL
) ENGINE = MyISAM COMMENT 'No transactions';

INSERT INTO import_log
SELECT i, CONCAT('Imported line ', i) FROM seed.n WHERE i <= 500;
INSERT INTO country_codes VALUES ('HR', 'Croatia'), ('IN', 'India'), ('JP', 'Japan'), ('NG', 'Nigeria'), ('PE', 'Peru'), ('PT', 'Portugal');
INSERT INTO `Order` VALUES (1, 'a', 'b', 'c', 'd'), (2, NULL, '', 'it''s', '雪');
INSERT INTO counters VALUES ('visits', 120), ('errors', 3);

USE demo;

CREATE TABLE type_zoo (
  id INT PRIMARY KEY,
  label VARCHAR(20) NOT NULL,
  tiny TINYINT, small_ SMALLINT, medium_ MEDIUMINT, int_ INT, big BIGINT,
  big_unsigned BIGINT UNSIGNED,
  flag BOOLEAN,
  bits BIT(8),
  dec_ DECIMAL(30, 10),
  float_ FLOAT, double_ DOUBLE,
  date_ DATE, time_ TIME(6), datetime_ DATETIME(6), timestamp_ TIMESTAMP(6) NULL, year_ YEAR,
  char_ CHAR(10), varchar_ VARCHAR(255), text_ TEXT, long_text LONGTEXT,
  latin1_ VARCHAR(50) CHARACTER SET latin1,
  binary_ BINARY(8), varbinary_ VARBINARY(64), blob_ BLOB,
  enum_ ENUM('red', 'green', 'blue'),
  set_ SET('a', 'b', 'c'),
  json_ JSON,
  point_ POINT, line_ LINESTRING, polygon_ POLYGON, geometry_ GEOMETRY
);

INSERT INTO type_zoo VALUES (
  1, 'ordinary', 1, 2, 3, 4, 5, 6, TRUE, b'10100101', 1234.5678, 1.5, 2.25,
  '2025-03-14', '12:34:56.789', '2025-03-14 12:34:56.123456', '2025-03-14 12:34:56.123456', 2025,
  'abc', 'A line of text', 'Two\nlines', 'longer text', 'café',
  UNHEX('0102030405060708'), UNHEX('DEADBEEF'), 'bytes', 'green', 'a,c',
  JSON_OBJECT('name', 'zoo', 'list', JSON_ARRAY(1, 2, 3)),
  ST_GeomFromText('POINT(1 2)'), ST_GeomFromText('LINESTRING(0 0,1 1,2 0)'),
  ST_GeomFromText('POLYGON((0 0,4 0,4 4,0 4,0 0))'), ST_GeomFromText('POINT(-9.1 38.7)')
);

INSERT INTO type_zoo VALUES (
  2, 'edge', -128, -32768, -8388608, -2147483648, -9223372036854775808, 18446744073709551615,
  FALSE, b'0', -99999999999999999999.9999999999, -3.402823e38, 1.7976931348623157e308,
  '1000-01-01', '-838:59:59', '9999-12-31 23:59:59.999999', '2038-01-19 03:14:07', 1901,
  '', '🦀 雪 \' " ` ; -- \\', '', ' leading and trailing ', '',
  UNHEX('0000000000000000'), '', '', 'red', '', 'null',
  ST_GeomFromText('POINT(0 0)'), ST_GeomFromText('LINESTRING(0 0,0 0)'),
  ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 0))'), ST_GeomFromText('GEOMETRYCOLLECTION EMPTY')
);

INSERT INTO type_zoo (id, label) VALUES (3, 'all null');

INSERT INTO type_zoo (id, label, varchar_, text_, long_text, blob_, json_) VALUES (
  4, 'very large', REPEAT('x', 255), REPEAT('lorem ipsum ', 5000), REPEAT('0123456789', 200000),
  REPEAT(UNHEX('FF00'), 30000),
  (SELECT JSON_ARRAYAGG(i) FROM seed.n WHERE i <= 5000)
);
