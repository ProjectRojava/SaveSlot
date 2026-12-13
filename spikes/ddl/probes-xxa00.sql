DROP SCHEMA IF EXISTS phase14_s26 CASCADE;
CREATE SCHEMA phase14_s26;
SET search_path = phase14_s26;
SET autocommit_before_ddl = off;
CREATE TABLE t (id INT PRIMARY KEY, a INT) WITH (schema_locked = false);
INSERT INTO t VALUES (1,1),(2,1);
\echo --- unlocked: unique index over duplicates in a txn with another statement
BEGIN;
ALTER TABLE t ADD COLUMN b INT;
CREATE UNIQUE INDEX t_a ON t (a);
COMMIT;
ROLLBACK;
SELECT column_name FROM information_schema.columns WHERE table_schema='phase14_s26' AND table_name='t' ORDER BY 1;
SELECT index_name FROM information_schema.statistics WHERE table_schema='phase14_s26' AND table_name='t' GROUP BY 1 ORDER BY 1;
\echo --- unlocked: DML then DDL, failing constraint validated at commit
BEGIN;
INSERT INTO t VALUES (3,2);
ALTER TABLE t ADD CONSTRAINT t_a_uq UNIQUE (a);
COMMIT;
ROLLBACK;
SELECT count(*) FROM t;
\echo --- schema_locked can be switched per table inside a txn?
CREATE TABLE u (id INT PRIMARY KEY);
BEGIN; ALTER TABLE u SET (schema_locked = false); ALTER TABLE u ADD COLUMN x INT; COMMIT;
ROLLBACK;
\echo --- primary default for new tables
SHOW create_table_with_schema_locked;
DROP SCHEMA phase14_s26 CASCADE;
