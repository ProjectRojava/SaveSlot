DROP MATERIALIZED VIEW "s"."totals";
ALTER TYPE "s"."mood" ADD VALUE 'calm' BEFORE 'happy';
ALTER TYPE "s"."mood" ADD VALUE 'wild';
ALTER DOMAIN "s"."amount" SET DEFAULT 2;
ALTER DOMAIN "s"."amount" DROP CONSTRAINT "amount_range";
[destructive: fails if existing values break the new rules] ALTER DOMAIN "s"."amount" SET NOT NULL;
[destructive: fails if existing values break the new rules] ALTER DOMAIN "s"."amount" ADD CONSTRAINT "amount_range" CHECK (VALUE > 1);
CREATE MATERIALIZED VIEW "s"."totals" WITH (fillfactor = 70) AS SELECT m
FROM diary;
CREATE INDEX "totals_m" ON "s"."totals" ("m");
