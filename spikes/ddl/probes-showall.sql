\timing on
SELECT count(*) FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog','information_schema','crdb_internal','pg_extension');
\o /dev/null
SHOW CREATE ALL TABLES;
