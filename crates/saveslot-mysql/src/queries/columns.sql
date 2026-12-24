SELECT table_name AS table_name,
       column_name AS name,
       ordinal_position AS ordinal,
       column_default AS default_value,
       is_nullable AS nullable,
       data_type AS data_type,
       column_type AS column_type,
       collation_name AS collation,
       extra AS extra,
       generation_expression AS generation_expression,
       column_comment AS comment
FROM information_schema.columns
WHERE table_schema = $1
ORDER BY table_name, ordinal_position
