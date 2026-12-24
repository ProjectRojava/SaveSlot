-- MySQL 8.0.16 and later: check names are unique per schema, so the join needs no table.
SELECT tc.table_name AS table_name,
       cc.constraint_name AS name,
       cc.check_clause AS clause,
       tc.enforced AS enforced,
       NULL AS level
FROM information_schema.table_constraints tc
JOIN information_schema.check_constraints cc
  ON cc.constraint_schema = tc.constraint_schema
 AND cc.constraint_name = tc.constraint_name
WHERE tc.table_schema = $1
  AND tc.constraint_type = 'CHECK'
ORDER BY tc.table_name, cc.constraint_name
