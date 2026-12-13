-- $1 = schema, $2 = view or materialized view. Not pg_get_viewdef(oid): CockroachDB's can return
-- the text of a same-named view of another schema.
select definition from pg_catalog.pg_views where schemaname = $1 and viewname = $2
union all
select definition from pg_catalog.pg_matviews where schemaname = $1 and matviewname = $2
