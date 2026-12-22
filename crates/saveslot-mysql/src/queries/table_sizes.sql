SELECT data_length, index_length
FROM information_schema.tables
WHERE table_schema = $1
  AND table_name = $2
