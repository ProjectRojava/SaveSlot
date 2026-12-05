-- Object model. Database-level objects: kind, catalog oid, oid, name, owner, extra 1, extra 2.
select 'fdw', '2328', w.oid::text, w.fdwname::text, pg_get_userbyid(w.fdwowner)::text, null::text, null::text
  from pg_catalog.pg_foreign_data_wrapper w
union all
select 'server', '1417', s.oid::text, s.srvname::text, pg_get_userbyid(s.srvowner)::text, w.fdwname::text, array_to_string(s.srvoptions, chr(31))
  from pg_catalog.pg_foreign_server s join pg_catalog.pg_foreign_data_wrapper w on w.oid = s.srvfdw
union all
select 'publication', '6104', p.oid::text, p.pubname::text, pg_get_userbyid(p.pubowner)::text,
       case when p.puballtables then 'all tables' end, null::text
  from pg_catalog.pg_publication p
union all
select 'subscription', '6100', s.oid::text, s.subname::text, pg_get_userbyid(s.subowner)::text, null::text, null::text
  from pg_catalog.pg_subscription s where s.subdbid = (select oid from pg_catalog.pg_database where datname = current_database())
union all
select 'event trigger', '3466', e.oid::text, e.evtname::text, pg_get_userbyid(e.evtowner)::text, e.evtevent::text, e.evtfoid::regproc::text
  from pg_catalog.pg_event_trigger e
