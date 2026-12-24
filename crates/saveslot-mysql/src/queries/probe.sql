-- Which optional parts of information_schema this server has (see CatalogShape).
SELECT table_name AS catalog_table, column_name AS catalog_column
FROM information_schema.columns
WHERE table_schema = 'information_schema'
  AND UPPER(table_name) IN ('STATISTICS', 'CHECK_CONSTRAINTS', 'TABLE_CONSTRAINTS')
  AND UPPER(column_name) IN ('EXPRESSION', 'CONSTRAINT_NAME', 'ENFORCED', 'LEVEL')
