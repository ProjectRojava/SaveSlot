SELECT table_rows AS estimated_rows
FROM information_schema.tables
WHERE table_schema = $1
  AND table_name = $2
