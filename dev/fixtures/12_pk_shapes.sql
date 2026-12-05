-- Primary key shapes: composite PK (column order differs from key order).
drop table if exists cpk;
create table cpk (a int, b int, c int, primary key (c, a));
insert into cpk select g % 7, g, g / 7 from generate_series(1, 50) g;
