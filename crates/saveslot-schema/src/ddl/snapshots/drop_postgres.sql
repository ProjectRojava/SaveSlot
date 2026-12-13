DROP VIEW IF EXISTS "s"."v" CASCADE;
ALTER TABLE "s"."child" DROP CONSTRAINT "child_parent";
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS "s"."child" CASCADE;
[destructive: the table and all its rows are deleted] DROP TABLE IF EXISTS "s"."parent" CASCADE;
[destructive: schema s is deleted] DROP SCHEMA IF EXISTS "s" CASCADE;
