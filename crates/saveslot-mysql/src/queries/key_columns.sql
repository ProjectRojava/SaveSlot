-- One row per column of a primary, unique or foreign key. No other information_schema table is
-- joined here: MariaDB opens every table of the schema again for each row of a join, which made a
-- schema of 250 tables take 6 seconds on a server holding 10,000. The kind of each key and the
-- rules of a foreign key come from their own queries and are matched in Rust.
SELECT table_name AS table_name,
       constraint_name AS name,
       column_name AS column_name,
       ordinal_position AS ordinal,
       referenced_table_schema AS ref_schema,
       referenced_table_name AS ref_table,
       referenced_column_name AS ref_column
FROM information_schema.key_column_usage
WHERE table_schema = $1
ORDER BY table_name, constraint_name, ordinal_position
