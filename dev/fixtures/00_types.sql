-- Diverse types for value-transport spikes and tests (PostgreSQL).
DROP TABLE IF EXISTS types_demo;
CREATE TABLE types_demo (
    id          bigint PRIMARY KEY,
    i           int,
    n           numeric(20, 6),
    f           float8,
    b           boolean,
    t           text,
    ba          bytea,
    ts          timestamptz,
    iv          interval,
    j           jsonb,
    u           uuid,
    ia          int[],
    ip          inet,
    tr          tsrange
);
INSERT INTO types_demo VALUES
 (1, 42, 12345.678901, 0.1, true, 'hello', '\xdeadbeef', '2024-02-29 12:34:56.789+00', '1 day 02:03:04', '{"a":[1,2,{"b":null}]}', '123e4567-e89b-12d3-a456-426614174000', '{1,2,NULL,4}', '192.168.0.1/24', '[2024-01-01,2024-02-01)'),
 (2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
 (3, -1, -0.000001, 1e308, false, '', '\x', 'infinity', '-1 year -2 mons', '[]', '00000000-0000-0000-0000-000000000000', '{}', '::1', 'empty'),
 (4, 0, 0, 'NaN', true, 'unicode: héllo 表 😀', decode(repeat('ab', 100000), 'hex'), '1999-12-31 23:59:59+05:30', '00:00:00', '"str"', 'ffffffff-ffff-ffff-ffff-ffffffffffff', '{{1,2},{3,4}}', '10.0.0.0/8', '[,)'),
 (5, 1, 1, 1, true, repeat('long text ', 10000), NULL, now(), '100 years', '{}', gen_random_uuid(), '{NULL}', '127.0.0.1', '(,2020-01-01)');
