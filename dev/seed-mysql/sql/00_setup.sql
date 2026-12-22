-- Everything is derived from hashes of row numbers and fixed dates: two builds hold the same data.
-- `seed` holds the helpers while the data is built; the last script drops it.
CREATE DATABASE seed;
-- A repeatable number in 0 .. n-1 for row i; `salt` picks an independent sequence.
CREATE FUNCTION seed.r(i BIGINT, salt INT, n INT) RETURNS INT DETERMINISTIC NO SQL
  RETURN CONV(LEFT(MD5(CONCAT(salt, ':', i)), 8), 16, 10) % n;

-- The numbers 1 .. 1,000,000, to generate rows from.
CREATE TABLE seed.n (i INT PRIMARY KEY);
CREATE TABLE seed.d (d INT PRIMARY KEY);
INSERT INTO seed.d VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9);
INSERT INTO seed.n
SELECT a.d + 10 * b.d + 100 * c.d + 1000 * d.d + 10000 * e.d + 100000 * f.d + 1
FROM seed.d a, seed.d b, seed.d c, seed.d d, seed.d e, seed.d f;

CREATE DATABASE analytics;
CREATE DATABASE hr;
CREATE DATABASE support;
CREATE DATABASE audit;
CREATE DATABASE legacy;
CREATE DATABASE demo;
