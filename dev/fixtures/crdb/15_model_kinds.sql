-- Object model fixture for CockroachDB (phase 10): the kinds it supports, in schema model_kinds.
drop schema if exists model_kinds cascade;
drop schema if exists model_other cascade;
create schema model_kinds;
create schema model_other;

create type model_kinds.mood as enum ('sad', 'ok', 'happy');
create sequence model_kinds.ticket_seq start 100;

create table model_other.region (id int primary key, name text not null);
create table model_kinds.account (
    id        int generated always as identity primary key,
    region_id int references model_other.region (id) on delete set null,
    email     text not null unique,
    mood      model_kinds.mood default 'ok',
    qty       int not null default 1 check (qty > 0),
    total     int generated always as (qty * 2) stored,
    note      text
);
comment on table model_kinds.account is 'Accounts';
comment on column model_kinds.account.email is 'Login e-mail';
create index account_lower_email on model_kinds.account (lower(email)) where qty > 0;
create index account_hash on model_kinds.account (note) using hash;
create table model_kinds.nokey (k int, v text);
create view model_kinds.rich_accounts as select a.id, a.email, r.name as region from model_kinds.account a left join model_other.region r on r.id = a.region_id;
create materialized view model_kinds.account_counts as select region_id, count(*) n from model_kinds.account group by region_id;
create function model_kinds.double_it(x int) returns int language sql immutable as 'select x * 2';
create procedure model_kinds.bump(x int) language sql as 'select 1';
grant select on model_kinds.account to public;
