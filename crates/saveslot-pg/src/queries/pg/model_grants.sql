-- Object model, level 3. $1 = schema oid. Explicit privileges on relations: oid, grantee, privilege,
-- grantable.
select c.oid::text,
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_class c, lateral aclexplode(c.relacl) x
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f', 'S') and c.relacl is not null
 order by c.oid, 2, 3
