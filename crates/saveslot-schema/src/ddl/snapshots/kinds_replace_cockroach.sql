DROP MATERIALIZED VIEW "s"."totals";
[destructive: the type is replaced; converting a column fails if it holds a value the new type does not accept] ALTER TYPE "s"."mood" RENAME TO "mood__old";
CREATE TYPE "s"."mood" AS ENUM ('sad');
ALTER TABLE "s"."diary" ALTER COLUMN "m" DROP DEFAULT;
[destructive: the type is replaced; converting a column fails if it holds a value the new type does not accept] ALTER TABLE "s"."diary" ALTER COLUMN "m" TYPE "s"."mood" USING "m"::text::"s"."mood";
ALTER TABLE "s"."diary" ALTER COLUMN "m" SET DEFAULT 'sad'::mood;
CREATE MATERIALIZED VIEW "s"."totals" AS SELECT m
FROM diary;
CREATE INDEX "totals_m" ON "s"."totals" ("m");
DROP TYPE "s"."mood__old";
