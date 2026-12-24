-- `PRIMARY KEY`, `UNIQUE` or `FOREIGN KEY` of each key (checks are read separately: their catalog
-- differs between MySQL and MariaDB).
SELECT table_name AS table_name,
       constraint_name AS name,
       constraint_type AS kind
FROM information_schema.table_constraints
WHERE table_schema = $1
  AND constraint_type IN ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY')
ORDER BY table_name, constraint_name
