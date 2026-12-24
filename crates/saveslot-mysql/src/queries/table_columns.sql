SELECT column_name AS name,
       column_type AS column_type,
       is_nullable AS nullable,
       extra AS extra
FROM information_schema.columns
WHERE table_schema = $1
  AND table_name = $2
ORDER BY ordinal_position
