-- One row per table, view or sequence of the schema. Lower-case aliases: MySQL 8 reports the
-- catalog's own column names in upper case.
SELECT t.table_name AS name,
       t.table_type AS table_type,
       t.engine AS engine,
       t.row_format AS row_format,
       t.table_collation AS collation,
       c.character_set_name AS charset,
       t.auto_increment AS auto_increment,
       t.table_comment AS comment,
       t.create_options AS create_options
FROM information_schema.tables t
LEFT JOIN information_schema.collation_character_set_applicability c
       ON c.collation_name = t.table_collation
WHERE t.table_schema = $1
ORDER BY t.table_name
