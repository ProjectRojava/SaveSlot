SELECT table_name AS table_name,
       index_name AS name,
       non_unique AS non_unique,
       seq_in_index AS seq,
       column_name AS column_name,
       collation AS direction,
       sub_part AS sub_part,
       index_type AS method,
       expression AS expression
FROM information_schema.statistics
WHERE table_schema = $1
ORDER BY table_name, index_name, seq_in_index
