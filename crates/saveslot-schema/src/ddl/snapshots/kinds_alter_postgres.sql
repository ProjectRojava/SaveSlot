DROP MATERIALIZED VIEW "s"."totals";
ALTER TABLE "s"."log" DETACH PARTITION "s"."log_1";
ALTER EXTENSION "citext" UPDATE TO '1.8';
ALTER TYPE "s"."mood" ADD VALUE 'calm' BEFORE 'happy';
ALTER TYPE "s"."mood" ADD VALUE 'wild';
ALTER TYPE "s"."pair" ALTER ATTRIBUTE "x" SET DATA TYPE bigint;
ALTER TYPE "s"."pair" DROP ATTRIBUTE "y";
ALTER TYPE "s"."pair" ADD ATTRIBUTE "z" text;
ALTER DOMAIN "s"."amount" SET DEFAULT 2;
ALTER DOMAIN "s"."amount" DROP CONSTRAINT "amount_range";
[destructive: fails if existing values break the new rules] ALTER DOMAIN "s"."amount" SET NOT NULL;
[destructive: fails if existing values break the new rules] ALTER DOMAIN "s"."amount" ADD CONSTRAINT "amount_range" CHECK (VALUE > 1);
ALTER TABLE "s"."log_1" SET UNLOGGED;
CREATE MATERIALIZED VIEW "s"."totals" WITH (fillfactor = 70) AS SELECT m
FROM diary;
CREATE INDEX "totals_m" ON "s"."totals" ("m");
