-- Everything is derived from hashes of row numbers and fixed dates: two builds hold the same data.
CREATE EXTENSION pg_trgm;
CREATE EXTENSION citext;
CREATE EXTENSION hstore;
CREATE EXTENSION btree_gist;

CREATE SCHEMA seed;
-- A repeatable number in 0 .. n-1 for row i; `salt` picks an independent sequence.
CREATE FUNCTION seed.r(i bigint, salt int, n int) RETURNS int LANGUAGE sql IMMUTABLE AS
  $$ SELECT (('x' || substr(md5(salt::text || ':' || i::text), 1, 8))::bit(32)::bigint % n)::int $$;
CREATE FUNCTION seed.pick(i bigint, salt int, items text[]) RETURNS text LANGUAGE sql IMMUTABLE AS
  $$ SELECT items[1 + seed.r(i, salt, cardinality(items))] $$;

CREATE SCHEMA shop;
CREATE SCHEMA hr;
CREATE SCHEMA support;
CREATE SCHEMA analytics;
CREATE SCHEMA audit;
CREATE SCHEMA legacy;
CREATE SCHEMA demo;
