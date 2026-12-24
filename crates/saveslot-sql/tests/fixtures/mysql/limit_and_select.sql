-- Cases are separated by lines of `----`. A case whose first line is `-- error` must not parse.
select a from t limit 5
----
select a from t limit 5, 10
----
select a from t order by a limit 10 offset 20
----
select a from t order by a desc limit 2, 3
----
select * from t where a > 1 group by a having count(*) > 1 order by a limit 1
----
(select a from t limit 1, 2) union all (select a from u limit 3)
----
select sql_calc_found_rows a from t limit 10
----
select a from t for update
----
select a from t lock in share mode
----
select a from t for update skip locked
----
select a from t where b <=> null
----
select straight_join a from t join u on t.id = u.id
----
select a from t straight_join u on t.id = u.id
----
select a from t, u where t.id = u.id
----
select a from t natural join u
----
select a from t join u using (id)
----
select `a b`, `t`.`c` from `my db`.`t`
----
select a from t where json_col -> '$.a' = 1
----
select json_col ->> '$.name' as n from t
----
select a from t where x regexp '^a' and y rlike 'b$' and z not regexp 'c'
----
select a div b, a mod b, a % b, a xor b from t
----
select 1 as `x`, 'it''s' as s, "dq" as d, 0x1F as h, b'101' as b, x'ff' as xx
----
select @a := 1, @b, @@global.x, @@session.y, @@z
----
select cast(a as signed), cast(b as unsigned integer), convert(c, char), convert(d using utf8mb4)
----
select cast(a as decimal(10, 2)), cast(b as char(10) character set utf8mb4), cast(c as json)
----
select a collate utf8mb4_bin from t
----
select _utf8mb4'abc', _binary 'x', n'abc'
----
select interval 1 day + now(), date_add(now(), interval 1 month), date_sub(a, interval '1:2' hour_minute)
----
select extract(year from d), timestampdiff(day, a, b), group_concat(a order by b separator ',') from t group by c
----
select group_concat(distinct a order by a desc separator '; ') from t
----
select if(a > 1, 'x', 'y'), ifnull(a, 0), coalesce(a, b), nullif(a, 0), case when a then 1 else 2 end from t
----
select match(a, b) against ('word' in boolean mode) from t
----
select match(a) against ('x' in natural language mode with query expansion) from t
----
select a, row_number() over (partition by b order by c) as rn from t
----
select sum(a) over (order by b rows between unbounded preceding and current row) from t
----
select a, rank() over w from t window w as (partition by b order by c)
----
with cte as (select 1 as a) select * from cte
----
with recursive r (n) as (select 1 union all select n + 1 from r where n < 5) select * from r
----
select * from t, lateral (select * from u where u.id = t.id limit 1) as l
----
select * from t join lateral (select 1) as x on true
----
select * from t partition (p0, p1)
----
select * from json_table('[1,2]', '$[*]' columns (v int path '$')) as jt
----
select distinctrow a from t
----
select high_priority a from t
----
select a from t into outfile '/tmp/x'
----
select a into @v from t limit 1
----
select a from t where b in (select c from u) and exists (select 1 from v where v.x = t.x)
----
select a from t where (a, b) in ((1, 2), (3, 4))
----
select a from t where a between 1 and 2 or a not between 3 and 4
----
select a from t where a like 'x%' escape '\\' or a not like 'y%'
----
select a from t where a is true and b is not false and c is unknown and d is null
----
select 1 from dual
----
select a from t use index (idx) where a = 1
----
select a from t ignore index (idx1, idx2) where a = 1
----
select a from t force index for order by (idx) order by a
----
select a from t use key for join (idx) join u force key (k) on t.id = u.id
----
select a from t as x use index () where a = 1
----
select a from t use index for group by (i) group by a
----
-- error
select a from t limit
----
-- error
select a from t where
----
-- error
select a from t use index idx
