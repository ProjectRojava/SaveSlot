\getenv scale SEED_SCALE
\if :{?scale}
\else
  \set scale 1
\endif

CREATE TABLE analytics.event (
  id bigint,
  at timestamptz,
  customer_id bigint,
  kind text NOT NULL,
  path text NOT NULL,
  client_ip inet,
  duration_ms int,
  payload jsonb,
  PRIMARY KEY (at, id)
) PARTITION BY RANGE (at);
CREATE TABLE analytics.event_2025q1 PARTITION OF analytics.event FOR VALUES FROM ('2025-01-01+00') TO ('2025-04-01+00');
CREATE TABLE analytics.event_2025q2 PARTITION OF analytics.event FOR VALUES FROM ('2025-04-01+00') TO ('2025-07-01+00');
CREATE TABLE analytics.event_2025q3 PARTITION OF analytics.event FOR VALUES FROM ('2025-07-01+00') TO ('2025-10-01+00');
CREATE TABLE analytics.event_2025q4 PARTITION OF analytics.event FOR VALUES FROM ('2025-10-01+00') TO ('2026-01-01+00');
-- One million events, 31 seconds apart, across the year.
INSERT INTO analytics.event
SELECT i, timestamptz '2025-01-01 00:00+00' + (i - 1) * (interval '31 second' / :scale),
  CASE WHEN seed.r(i, 140, 3) > 0 THEN 1 + seed.r(i, 141, 20000) END,
  (ARRAY['view','view','view','click','add_to_cart','checkout'])[1 + seed.r(i, 142, 6)],
  '/products/' || (1 + seed.r(i, 143, 2000)),
  ('10.' || seed.r(i, 144, 250) || '.' || seed.r(i, 145, 250) || '.1')::inet,
  seed.r(i, 146, 30000),
  CASE WHEN seed.r(i, 147, 10) = 0 THEN jsonb_build_object('ref', 'newsletter', 'n', i % 100) END
FROM generate_series(1, 1000000 * :scale) i;
CREATE INDEX event_customer_idx ON analytics.event (customer_id);

CREATE MATERIALIZED VIEW analytics.daily_sales AS
SELECT (o.placed_at AT TIME ZONE 'UTC')::date AS day, count(DISTINCT o.id) AS orders, sum(i.line_total) AS revenue
FROM shop.orders o JOIN shop.order_item i ON i.order_id = o.id
WHERE o.status <> 'cancelled'
GROUP BY 1;
CREATE UNIQUE INDEX daily_sales_day_idx ON analytics.daily_sales (day);

-- What old databases tend to contain.
CREATE TABLE legacy.import_rows (source text, line int, raw text);
COMMENT ON TABLE legacy.import_rows IS 'No key: rows repeat, so SaveSlot must not offer editing.';
INSERT INTO legacy.import_rows
SELECT 'batch-' || (i % 3), i % 1000, CASE i % 5 WHEN 0 THEN NULL WHEN 1 THEN '' ELSE 'a;b;c' END
FROM generate_series(1, 5000) i;
CREATE TABLE legacy.country (iso2 char(2) NOT NULL UNIQUE, name text NOT NULL);
INSERT INTO legacy.country VALUES ('BR','Brazil'), ('DE','Germany'), ('FR','France'), ('IN','India'), ('JP','Japan');
CREATE TABLE legacy."Mixed Case Table" (
  "ID" int PRIMARY KEY,
  "select" text,
  "with space" text,
  "quote""d" text
);
INSERT INTO legacy."Mixed Case Table"
SELECT i, 'from ' || i, 'a b', 'say "hi"' FROM generate_series(1, 50) i;

CREATE TYPE demo.point3 AS (x int, y int, z int);
CREATE TABLE demo.type_zoo (
  id int PRIMARY KEY,
  label text,
  c_smallint smallint, c_bigint bigint, c_numeric numeric, c_real real, c_double double precision,
  c_money money, c_bool boolean, c_char char(5), c_varchar varchar(20), c_text text, c_bytea bytea,
  c_date date, c_time time, c_timetz timetz, c_timestamp timestamp, c_timestamptz timestamptz,
  c_interval interval, c_uuid uuid, c_json json, c_jsonb jsonb, c_xml xml, c_inet inet, c_cidr cidr,
  c_macaddr macaddr, c_bit bit(8), c_int_array int[], c_text_array text[], c_range int4range,
  c_composite demo.point3, c_tsvector tsvector
);
INSERT INTO demo.type_zoo VALUES
 (1, 'ordinary', 1, 2, 3.14, 1.5, 2.5, 9.99, true, 'ab', 'varchar', 'text', '\xdeadbeef',
  '2025-06-15', '13:45:30', '13:45:30+02', '2025-06-15 13:45:30', '2025-06-15 13:45:30+00',
  '1 year 2 months 3 days 04:05:06', '00000000-0000-4000-8000-000000000001', '{"a": 1}', '{"b": [1, 2]}',
  '<a>b</a>', '192.168.1.10', '10.0.0.0/8', '08:00:2b:01:02:03', B'10101010', '{1,2,3}', '{a,b}', '[1,10)',
  (1, 2, 3), 'a fat cat'),
 (2, 'edges', -32768, 9223372036854775807, 123456789012345678901234567890.123456789, 'NaN', '-Infinity', -1.00,
  false, '', '', E'quotes \' " and\nnewlines\t| <tags> & emoji 🚀 中文', '\x', '0001-01-01', '00:00', '23:59:59.999999-12',
  'infinity', '-infinity', '-1 day', 'ffffffff-ffff-ffff-ffff-ffffffffffff', 'null', '[]', '', '::1', '2001:db8::/32',
  'ff:ff:ff:ff:ff:ff', B'00000000', '{}', ARRAY['NULL', NULL, 'a,b', '{}', '"'], 'empty', (NULL, 0, NULL), ''),
 (3, 'all null', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
  NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
INSERT INTO demo.type_zoo (id, label, c_text, c_jsonb)
VALUES (4, 'large values', repeat('0123456789', 100000),
  (SELECT jsonb_agg(jsonb_build_object('n', g, 'name', 'item ' || g)) FROM generate_series(1, 2000) g));
