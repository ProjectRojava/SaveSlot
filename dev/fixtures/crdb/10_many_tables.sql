-- 500 generated tables in schema "many" for sidebar performance checks (psql \gexec works on PG and CRDB).
drop schema if exists many cascade;
create schema many;
select format('create table many.tbl_%s (id int primary key)', lpad(g::text, 4, '0')) from generate_series(1, 500) g \gexec
create table many.orders (id int primary key);
create table many.order_items (id int primary key);
