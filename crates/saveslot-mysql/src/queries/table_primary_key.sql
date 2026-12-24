SELECT column_name AS name,
       seq_in_index AS position
FROM information_schema.statistics
WHERE table_schema = $1
  AND table_name = $2
  AND index_name = 'PRIMARY'
ORDER BY seq_in_index
