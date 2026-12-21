-- Cases are separated by lines of `----`. A case whose first line is `-- error` must not parse.
create procedure p() select 1
----
create procedure p(in a int, out b varchar(10), inout c int) begin set b = 'x'; set c = c + a; end
----
create procedure p() begin declare n int default 0; while n < 3 do set n = n + 1; end while; select n; end
----
create definer = `root`@`localhost` procedure p() sql security definer begin select 1; end
----
create function f(a int) returns int deterministic return a + 1
----
create function f(a int, b int) returns int deterministic reads sql data begin return a + b; end
----
create function f() returns varchar(10) charset utf8mb4 no sql begin return 'x'; end
----
create function if not exists f() returns int return 1
----
create or replace function f() returns int return 1
----
create procedure p() comment 'c' language sql contains sql begin select 1; end
----
create trigger t before insert on x for each row set new.a = 1
----
create trigger t after update on x for each row begin insert into log values (old.a, new.a); end
----
create trigger t before delete on x for each row follows other begin insert into l values (1); end
----
create trigger if not exists t before insert on x for each row precedes other set new.a = 1
----
create definer = current_user trigger t after insert on x for each row begin if new.a < 0 then set new.a = 0; end if; end
----
create event e on schedule every 1 day do update t set a = a + 1
----
create event e on schedule at current_timestamp + interval 1 hour on completion preserve do begin delete from t; end
----
create event if not exists e on schedule every 5 minute starts now() ends now() + interval 1 year disable do call p()
----
alter event e disable
----
alter event e rename to f
----
drop procedure p
----
drop procedure if exists p
----
drop function if exists f
----
drop trigger if exists d.t
----
drop event if exists e
----
call p()
----
call p(1, 'x', @v)
----
call db.p
----
do sleep(1)
----
-- error
create procedure p( begin end
----
-- error
create trigger t before insert on x
----
-- error
create function f() returns
