-- Object model, level 3. $1 = schema oid. Explicit privileges: catalog oid, object oid, column
-- name (empty for the object itself), grantee, privilege, grantable. The owner's own privileges
-- follow the owner and are left out. Routines and types without an ACL have the built-in default
-- (PUBLIC may execute and use), so it is read in their place.
select '1259', c.oid::text, ''::text,
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_class c, lateral aclexplode(c.relacl) x
 where c.relnamespace = $1::text::oid and c.relkind in ('r', 'p', 'v', 'm', 'f', 'S') and c.relacl is not null
   and x.grantee <> c.relowner
union all
select '1259', c.oid::text, a.attname::text,
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_class c
  join pg_catalog.pg_attribute a on a.attrelid = c.oid, lateral aclexplode(a.attacl) x
 where c.relnamespace = $1::text::oid and a.attnum > 0 and not a.attisdropped and a.attacl is not null
   and x.grantee <> c.relowner
union all
select '1255', p.oid::text, '',
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_proc p, lateral aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) x
 where p.pronamespace = $1::text::oid and x.grantee <> p.proowner
union all
select '1247', t.oid::text, '',
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_type t, lateral aclexplode(coalesce(t.typacl, acldefault('T', t.typowner))) x
 where t.typnamespace = $1::text::oid and t.typtype in ('e', 'd', 'c', 'r') and x.grantee <> t.typowner
union all
select '2615', n.oid::text, '',
       case when x.grantee = 0 then 'PUBLIC' else pg_get_userbyid(x.grantee)::text end,
       x.privilege_type::text, x.is_grantable::text
  from pg_catalog.pg_namespace n, lateral aclexplode(n.nspacl) x
 where n.oid = $1::text::oid and n.nspacl is not null and x.grantee <> n.nspowner
 order by 1, 2, 3, 4, 5
