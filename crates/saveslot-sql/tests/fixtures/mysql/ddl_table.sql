-- Cases are separated by lines of `----`. A case whose first line is `-- error` must not parse.
create table t (id int primary key auto_increment, name varchar(20) not null default '')
----
create table t (id int unsigned not null auto_increment, primary key (id)) engine=InnoDB
----
create table t (id bigint unsigned zerofill) engine = InnoDB default charset = utf8mb4 collate = utf8mb4_unicode_ci
----
create table t (id int) engine=InnoDB auto_increment=100 row_format=dynamic comment='a table' default character set utf8mb4
----
create table if not exists t (id int) engine=MyISAM, comment='x'
----
create table t (a int, b int, key idx_a (a), unique key uq_b (b), index idx_ab (a, b))
----
create table t (a varchar(255), key idx_a (a(10)), index (a desc))
----
create table t (a text, fulltext key ft (a), fulltext index ft2 (a) with parser ngram)
----
create table t (g geometry not null, spatial key sp (g))
----
create table t (a int, constraint pk primary key (a), constraint fk foreign key (a) references u (id) on delete cascade on update set null)
----
create table t (a int, foreign key (a) references u (id))
----
create table t (a int, constraint c check (a > 0))
----
create table t (a int check (a > 0), b int constraint chk check (b < 5) not enforced)
----
create table t (a int, b int generated always as (a + 1) virtual, c int as (a * 2) stored)
----
create table t (a int, b int generated always as (a + 1) stored not null)
----
create table t (a timestamp default current_timestamp on update current_timestamp)
----
create table t (a datetime(6) default current_timestamp(6) on update current_timestamp(6))
----
create table t (a int invisible, b int visible)
----
create table t (a int comment 'the a column', b varchar(10) character set latin1 collate latin1_bin)
----
create table t (a enum('x', 'y', 'it''s') not null default 'x', b set('p', 'q'))
----
create table t (a decimal(10, 2) not null, b float(7, 3), c double precision, d bit(8), e year)
----
create table t (a json, b blob, c tinyblob, d longtext, e mediumint unsigned)
----
create table t (a int default (uuid_short()), b int default 0)
----
create table t (a int) partition by hash (a) partitions 4
----
create table t (a int, b int) partition by range (a) (partition p0 values less than (10), partition p1 values less than maxvalue)
----
create table t like u
----
create table t as select * from u
----
create table t (a int) engine=InnoDB select a from u
----
create temporary table t (a int)
----
create table t (a int, b int, primary key (a, b) using btree)
----
create table t (a int, index using hash (a))
----
create table t (a int, key idx (a) key_block_size=8 comment 'c' invisible)
----
create table `my t` (`my col` int)
----
create table db.t (a int)
----
alter table t add column b int after a
----
alter table t add column b int first, add index idx_b (b)
----
alter table t drop column b, drop index idx_b, drop primary key
----
alter table t modify column a bigint not null
----
alter table t change a b int
----
alter table t change column a b varchar(10) not null default ''
----
alter table t rename to u
----
alter table t rename column a to b
----
alter table t rename index a to b
----
alter table t add unique key uq (a), add constraint fk foreign key (a) references u (id)
----
alter table t drop foreign key fk
----
alter table t drop check c
----
alter table t engine = InnoDB, algorithm = inplace, lock = none
----
alter table t add column b int, algorithm=instant
----
alter table t alter column a set default 1
----
alter table t alter column a drop default
----
alter table t alter index idx invisible
----
alter table t convert to character set utf8mb4 collate utf8mb4_bin
----
alter table t auto_increment = 5
----
alter table t add partition (partition p2 values less than (30))
----
alter table t add fulltext index ft (a)
----
alter table t add column (b int, c int)
----
create index idx on t (a)
----
create unique index idx on t (a, b desc) using btree
----
create fulltext index ft on t (a)
----
create spatial index sp on t (g)
----
create index idx on t (a(10)) algorithm=inplace lock=none
----
create index idx on t ((a + 1))
----
drop index idx on t
----
drop index idx on t algorithm=inplace
----
drop table if exists a, b
----
drop table t restrict
----
drop temporary table if exists t
----
drop database if exists d
----
create database d default character set utf8mb4 collate utf8mb4_bin
----
create schema if not exists d charset=utf8mb4
----
alter database d character set = utf8mb4
----
rename table a to b, c to d
----
create view v as select a from t
----
create or replace algorithm = merge definer = `u`@`h` sql security invoker view v (x) as select a from t with check option
----
create view v as select 1
----
drop view if exists v
----
-- error
create table t (a int
----
-- error
create table t ( )
----
-- error
alter table t add
