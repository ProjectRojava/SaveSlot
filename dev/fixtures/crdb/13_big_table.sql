-- 1,000,000 rows for paging / sort / cancel checks (loads in a few seconds).
drop table if exists big;
create table big (id bigint primary key, email text, payload text, created timestamptz);
insert into big
select g,
       case when g % 10 = 0 then null else 'user' || g || '@example.com' end,
       md5(g::text),
       timestamptz '2024-01-01' + (g || ' seconds')::interval
from generate_series(1, 1000000) g;
analyze big;
