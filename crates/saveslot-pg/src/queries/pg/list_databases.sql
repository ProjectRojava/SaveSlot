select d.datname::text as name,
       pg_get_userbyid(d.datdba)::text as owner,
       shobj_description(d.oid, 'pg_database')::text as comment
from pg_catalog.pg_database d
where d.datallowconn
order by d.datname
