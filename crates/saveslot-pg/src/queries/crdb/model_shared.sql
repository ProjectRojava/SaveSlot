-- Object model (CockroachDB): database-level objects. kind, catalog oid, oid, name, owner, extra 1,
-- extra 2. Regions of the database and changefeed jobs; other jobs are loaded on demand by the
-- explorer, not cached.
select 'region', '0', r.region::text, r.region::text, null::text, array_to_string(r.zones, chr(31)), null::text
  from [SHOW REGIONS FROM DATABASE] r
union all
select 'changefeed', '0', j.job_id::text, coalesce(j.description, '')::text, j.user_name::text, j.status::text, j.sink_uri::text
  from [SHOW CHANGEFEED JOBS] j
