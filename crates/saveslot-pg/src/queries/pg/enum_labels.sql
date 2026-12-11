-- $1 = the enum type's oid as text. Labels in their declared order; empty for any other type.
-- CockroachDB serves pg_enum too, so it uses this file.
select e.enumlabel
from pg_catalog.pg_enum e
where e.enumtypid = $1::text::oid
order by e.enumsortorder
