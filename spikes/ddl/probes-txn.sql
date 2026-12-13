DROP SCHEMA IF EXISTS phase14_s26 CASCADE;
CREATE SCHEMA phase14_s26;
SET search_path = phase14_s26;
SHOW autocommit_before_ddl;
SET autocommit_before_ddl = off;
CREATE TABLE t (id INT PRIMARY KEY, a INT, s TEXT);
INSERT INTO t VALUES (1,1,'10'),(2,1,'x');
CREATE TABLE base (id INT PRIMARY KEY);
CREATE VIEW v1 AS SELECT id FROM base;
\echo --- rollback of drop cascade
BEGIN; DROP TABLE base CASCADE; ROLLBACK;
SELECT count(*) FROM v1;
\echo --- unique index over duplicates inside txn
BEGIN;
ALTER TABLE t ADD COLUMN b INT;
CREATE UNIQUE INDEX t_a ON t (a);
COMMIT;
ROLLBACK;
SELECT column_name FROM information_schema.columns WHERE table_schema='phase14_s26' AND table_name='t' ORDER BY 1;
\echo --- failing check inside txn
BEGIN;
ALTER TABLE t ADD COLUMN c INT;
ALTER TABLE t ADD CONSTRAINT t_chk CHECK (a > 5);
COMMIT;
ROLLBACK;
SELECT column_name FROM information_schema.columns WHERE table_schema='phase14_s26' AND table_name='t' ORDER BY 1;
\echo --- add column with failing default expression, evaluated by the backfill
BEGIN;
ALTER TABLE t ADD COLUMN e INT;
ALTER TABLE t ADD COLUMN d INT NOT NULL DEFAULT (1/0);
COMMIT;
ROLLBACK;
\echo --- column type change in txn
BEGIN; ALTER TABLE t ALTER COLUMN a TYPE TEXT; COMMIT;
ROLLBACK;
BEGIN; ALTER TABLE t ADD COLUMN f INT; ALTER TABLE t ALTER COLUMN s TYPE VARCHAR(40); COMMIT;
ROLLBACK;
\echo --- enum value used in the same txn
CREATE TYPE mood AS ENUM ('a');
CREATE TABLE m (v mood);
BEGIN; ALTER TYPE mood ADD VALUE 'c'; INSERT INTO m VALUES ('c'); COMMIT;
ROLLBACK;
\echo --- several kinds in one txn
BEGIN;
CREATE TABLE n (id INT PRIMARY KEY);
ALTER TABLE n ADD COLUMN x INT;
CREATE INDEX n_x ON n (x);
CREATE VIEW nv AS SELECT x FROM n;
COMMIT;
\echo --- timing
\timing on
CREATE TABLE tm (id INT PRIMARY KEY, a INT);
ALTER TABLE tm ADD COLUMN b INT;
CREATE INDEX tm_a ON tm (a);
ALTER TABLE tm ALTER COLUMN b SET NOT NULL;
ALTER TABLE tm ADD CONSTRAINT tm_fk FOREIGN KEY (a) REFERENCES n (id);
CREATE VIEW tmv AS SELECT a FROM tm;
DROP VIEW tmv;
ALTER TABLE tm DROP COLUMN b;
DROP TABLE tm;
\timing off
DROP SCHEMA phase14_s26 CASCADE;
