-- $1 = schema name. The schema's oid as text (model queries filter by namespace oid: much faster on CockroachDB).
select oid::text from pg_catalog.pg_namespace where nspname = $1
