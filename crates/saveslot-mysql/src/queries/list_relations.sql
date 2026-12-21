-- One row per table or view of the schema, for the explorer and completion: one query, whatever
-- the schema's size. `table_rows` is InnoDB's estimate and NULL for a view; MySQL puts the word
-- VIEW in a view's comment, which the caller drops. MariaDB sequences are not relations here.
SELECT table_name AS name,
       table_type AS table_type,
       table_rows AS estimated_rows,
       table_comment AS comment
FROM information_schema.tables
WHERE table_schema = $1
  AND table_type IN ('BASE TABLE', 'VIEW', 'SYSTEM VIEW')
ORDER BY table_name
