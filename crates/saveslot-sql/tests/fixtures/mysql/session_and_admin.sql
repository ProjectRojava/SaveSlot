-- Cases are separated by lines of `----`. A case whose first line is `-- error` must not parse.
use db
----
set @a = 1
----
set @a = 1, @b := 2
----
set session sql_mode = 'ANSI_QUOTES'
----
set @@session.sql_mode = 'x', @@global.max_connections = 10
----
set global wait_timeout = 100
----
set names utf8mb4
----
set names utf8mb4 collate utf8mb4_bin
----
set character set utf8mb4
----
set transaction isolation level read committed
----
set session transaction read only
----
start transaction
----
start transaction read only
----
start transaction with consistent snapshot
----
begin
----
begin work
----
commit
----
commit and no chain
----
rollback work
----
savepoint sp1
----
rollback to savepoint sp1
----
rollback to sp1
----
release savepoint sp1
----
lock tables t read, u write
----
unlock tables
----
show tables
----
show full tables from db like 'a%'
----
show create table t
----
show columns from t
----
show full columns from t from db
----
show index from t
----
show databases
----
show variables like 'sql_mode'
----
show global status
----
show processlist
----
show full processlist
----
show warnings
----
show engines
----
show create procedure p
----
show table status from db
----
describe t
----
desc t
----
explain select 1
----
explain format=json select 1
----
explain analyze select 1
----
analyze table t
----
optimize table t
----
check table t
----
repair table t
----
flush tables
----
flush privileges
----
kill 5
----
kill query 5
----
grant select, insert on db.* to 'u'@'%'
----
revoke select on db.* from 'u'@'%'
----
create user 'u'@'%' identified by 'x'
----
drop user if exists 'u'@'%'
----
prepare s from 'select ?'
----
execute s using @a
----
deallocate prepare s
----
handler t open
----
-- error
use
----
-- error
show
