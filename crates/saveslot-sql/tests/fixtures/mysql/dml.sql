-- Cases are separated by lines of `----`. A case whose first line is `-- error` must not parse.
insert into t (a, b) values (1, 2)
----
insert into t values (1, 2), (3, 4)
----
insert into t set a = 1, b = 2
----
insert into t (a) select a from u
----
insert ignore into t (a) values (1)
----
insert low_priority into t (a) values (1)
----
insert into t (a, b) values (1, 2) on duplicate key update b = values(b)
----
insert into t (a, b) values (1, 2) on duplicate key update b = b + 1, a = a
----
insert into t (a, b) values (1, 2) as new on duplicate key update b = new.b
----
insert into t (a, b) values (1, 2) as new(x, y) on duplicate key update b = y
----
insert into t (a) select a from u on duplicate key update a = a + 1
----
insert into t () values ()
----
insert into t values ()
----
insert into t partition (p0) (a) values (1)
----
replace into t (a, b) values (1, 2)
----
replace t (a) values (1)
----
replace into t set a = 1
----
replace into t (a) select a from u
----
replace low_priority into t values (1)
----
update t set a = 1 where id = 2
----
update t set a = 1, b = b + 1 order by id limit 5
----
update low_priority ignore t set a = 1
----
update t1 join t2 on t1.id = t2.id set t1.a = t2.a where t2.b > 1
----
update t1, t2 set t1.a = t2.a where t1.id = t2.id
----
update t1 inner join t2 using (id) set t1.a = 1
----
update t1 left join t2 on t1.id = t2.id set t1.a = 1, t2.b = 2 where t1.x = 3
----
update t set a = default
----
delete from t where id = 1
----
delete from t order by id limit 10
----
delete low_priority quick ignore from t where a = 1
----
delete t1 from t1 join t2 on t1.id = t2.id where t2.x = 1
----
delete t1, t2 from t1 inner join t2 on t1.id = t2.id
----
delete from t1 using t1 join t2 on t1.id = t2.id where t2.x = 1
----
delete from t1, t2 using t1, t2 where t1.id = t2.id
----
delete t from t where a = 1
----
delete from t partition (p0) where a = 1
----
truncate table t
----
truncate t
----
load data infile '/tmp/x' into table t fields terminated by ',' lines terminated by '\n'
----
-- error
replace into
----
-- error
insert into t (a) values (1) on duplicate key
----
-- error
update t1 left join t2 set a = 1
