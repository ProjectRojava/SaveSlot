-- Object model fixture (phase 10): one object of every kind the model covers, in schema model_kinds
-- (and a second schema for cross-schema references). Idempotent.
drop schema if exists model_kinds cascade;
drop schema if exists model_other cascade;
drop publication if exists model_pub;
drop server if exists model_srv cascade;
drop foreign data wrapper if exists model_fdw cascade;
drop event trigger if exists model_evt;
drop function if exists model_evt_fn();
create schema model_kinds;
create schema model_other;

create type model_kinds.mood as enum ('sad', 'ok', 'happy');
create type model_kinds.pair as (a int, b text);
create type model_kinds.span as range (subtype = int);
create domain model_kinds.posint as int check (value > 0);
create collation model_kinds.nocase (provider = icu, locale = 'und-u-ks-level2', deterministic = false);
create sequence model_kinds.ticket_seq start 100;

create table model_other.region (id int primary key, name text not null);
create table model_kinds.account (
    id        int generated always as identity primary key,
    region_id int references model_other.region (id) on delete set null,
    email     text not null unique,
    mood      model_kinds.mood default 'ok',
    qty       model_kinds.posint default 1,
    total     int generated always as (qty * 2) stored,
    note      text collate "C"
);
comment on table model_kinds.account is 'Accounts';
comment on column model_kinds.account.email is 'Login e-mail';
create index account_lower_email on model_kinds.account (lower(email)) where qty > 0;
alter table model_kinds.account enable row level security;
create policy account_own on model_kinds.account for select using (qty > 0);
create unlogged table model_kinds.scratch (k int, v text);

create table model_kinds.event (at timestamptz not null, kind text) partition by range (at);
create table model_kinds.event_2024 partition of model_kinds.event for values from ('2024-01-01') to ('2025-01-01');

create view model_kinds.rich_accounts as select a.id, a.email, r.name as region from model_kinds.account a left join model_other.region r on r.id = a.region_id;
create materialized view model_kinds.account_counts as select region_id, count(*) n from model_kinds.account group by region_id;
create index account_counts_region on model_kinds.account_counts (region_id);

create function model_kinds.double_it(x int) returns int language sql immutable as 'select x * 2';
create procedure model_kinds.bump(x int) language sql as 'select 1';
create function model_kinds.sfunc(state int, v int) returns int language sql as 'select state + v';
create aggregate model_kinds.total_of(int) (sfunc = model_kinds.sfunc, stype = int, initcond = '0');
create function model_kinds.nc_eq(a text, b text) returns boolean language sql as 'select lower(a) = lower(b)';
create operator model_kinds.=== (leftarg = text, rightarg = text, function = model_kinds.nc_eq);

create function model_kinds.touch() returns trigger language plpgsql as $$ begin new.note := coalesce(new.note, 'x'); return new; end $$;
create trigger account_touch before insert or update on model_kinds.account for each row execute function model_kinds.touch();
create rule scratch_ignore as on delete to model_kinds.scratch where old.k = -1 do instead nothing;

create extension if not exists pg_trgm with schema model_kinds;
create foreign data wrapper model_fdw;
create server model_srv foreign data wrapper model_fdw options (host 'example.invalid');
create foreign table model_kinds.remote_t (id int) server model_srv;
create publication model_pub for table model_kinds.account;
create function model_evt_fn() returns event_trigger language plpgsql as $$ begin null; end $$;
create event trigger model_evt on ddl_command_end execute function model_evt_fn();

grant select on model_kinds.account to public;
