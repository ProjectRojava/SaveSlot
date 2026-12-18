-- The columns of foreign keys of other tables of the same database that point at one table ($1
-- database, $2 table). Only the same database: asking for the whole server makes MariaDB open every
-- table on it (3 seconds at 10,000 tables, growing with the server), and a join of two
-- information_schema tables does the same per row. The rules come from `referencing_rules.sql`.
SELECT table_name AS table_name,
       constraint_name AS name,
       column_name AS column_name,
       referenced_column_name AS ref_column
FROM information_schema.key_column_usage
WHERE table_schema = $1
  AND referenced_table_schema = $1
  AND referenced_table_name = $2
ORDER BY table_name, constraint_name, ordinal_position
