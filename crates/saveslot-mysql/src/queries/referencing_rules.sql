-- `ON UPDATE` and `ON DELETE` of the foreign keys of the same database that point at one table
-- ($1 database, $2 table).
SELECT table_name AS table_name,
       constraint_name AS name,
       update_rule AS update_rule,
       delete_rule AS delete_rule
FROM information_schema.referential_constraints
WHERE constraint_schema = $1
  AND unique_constraint_schema = $1
  AND referenced_table_name = $2
ORDER BY table_name, constraint_name
