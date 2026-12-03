-- CockroachDB variant (no tsrange, different bytea/float literals).
DROP TABLE IF EXISTS types_demo;
CREATE TABLE types_demo (
    id  INT8 PRIMARY KEY,
    i   INT4, n DECIMAL(20, 6), f FLOAT8, b BOOL, t STRING, ba BYTES,
    ts  TIMESTAMPTZ, iv INTERVAL, j JSONB, u UUID, ia INT4[], ip INET
);
INSERT INTO types_demo VALUES
 (1, 42, 12345.678901, 0.1, true, 'hello', '\xdeadbeef', '2024-02-29 12:34:56.789+00', '1 day 02:03:04', '{"a":[1,2,{"b":null}]}', '123e4567-e89b-12d3-a456-426614174000', ARRAY[1,2,NULL,4], '192.168.0.1/24'),
 (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
 (3, -1, -0.000001, 1e308, false, '', '\x', '1999-12-31 23:59:59+05:30', '-1 year -2 mons', '[]', '00000000-0000-0000-0000-000000000000', ARRAY[]:::INT4[], '::1'),
 (4, 0, 0, 'NaN', true, 'unicode: héllo 表 😀', '\xab', '2000-01-01 00:00:00+00', '00:00:00', '"str"', 'ffffffff-ffff-ffff-ffff-ffffffffffff', ARRAY[1,2], '10.0.0.0/8');
