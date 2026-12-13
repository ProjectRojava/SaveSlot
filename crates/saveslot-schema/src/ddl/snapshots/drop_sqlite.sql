[Before] PRAGMA foreign_keys = off;
DROP VIEW IF EXISTS "s"."v";
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS "s"."child";
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS "s"."parent";
[After] PRAGMA foreign_keys = on;
