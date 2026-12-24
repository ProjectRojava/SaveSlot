-- Parsed with `mariadb: true`. Cases are separated by lines of `----`; `-- error` must not parse.
create sequence s
----
create sequence if not exists s start with 1 increment by 2 minvalue 1 maxvalue 100 cache 10 cycle
----
create or replace sequence s nocycle
----
drop sequence if exists s
----
alter sequence s restart with 5
----
select nextval(s), lastval(s), previous value for s, next value for s
----
insert into t (a) values (1) returning id
----
insert into t (a) values (1), (2) returning id, a + 1 as b
----
insert into t (a) select a from u returning *
----
replace into t (a) values (1) returning a
----
delete from t where a = 1 returning a
----
delete from t where a = 1 returning *
----
create table t (a int, start_ts timestamp(6) generated always as row start, end_ts timestamp(6) generated always as row end, period for system_time (start_ts, end_ts)) with system versioning
----
create table t (a int) with system versioning
----
create table t (a int, s date, e date, period for p (s, e))
----
alter table t add system versioning
----
alter table t drop system versioning
----
select * from t for system_time as of timestamp '2020-01-01'
----
select * from t for system_time all
----
select * from t for system_time between timestamp '2020-01-01' and timestamp '2021-01-01'
----
create table t (a int, b int as (a + 1) persistent)
----
create table t (a int, b int as (a + 1) virtual)
----
create table t (a int invisible)
----
create table t (id uuid primary key, ip inet6, ip4 inet4)
----
begin not atomic declare n int default 0; set n = 1; select n; end
----
create table t (a int) page_checksum=1 transactional=1
----
create index idx on t (a) ignored
----
alter table t add index idx (a) not ignored
----
select a from t offset 5 rows fetch next 3 rows only
----
-- error
create sequence
----
-- error
insert into t (a) values (1) returning
