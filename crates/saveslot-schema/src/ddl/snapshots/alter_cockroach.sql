DROP VIEW "s"."v";
ALTER TABLE "s"."child" DROP CONSTRAINT "qty_positive";
DROP INDEX "s"."child"@"child_name" CASCADE;
[destructive: column twice and its data are deleted] ALTER TABLE "s"."child" DROP COLUMN "twice";
ALTER TABLE "s"."child" ALTER COLUMN "qty" DROP DEFAULT;
[destructive: NOT NULL on qty fails if it holds NULLs] ALTER TABLE "s"."child" ALTER COLUMN "qty" TYPE bigint USING "qty"::bigint;
[destructive: NOT NULL on qty fails if it holds NULLs] ALTER TABLE "s"."child" ALTER COLUMN "qty" SET NOT NULL;
ALTER TABLE "s"."child" ALTER COLUMN "qty" SET DEFAULT 2;
ALTER TABLE "s"."child" ADD COLUMN "note" text;
CREATE INDEX "child_note" ON "s"."child" ("note");
CREATE VIEW "s"."v" AS SELECT id
FROM child;
