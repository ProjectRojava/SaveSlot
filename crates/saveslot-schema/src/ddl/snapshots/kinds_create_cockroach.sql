CREATE SCHEMA "s";
CREATE TYPE "s"."mood" AS ENUM ('sad', 'happy');
CREATE TYPE "s"."pair" AS ("x" int4, "y" text);
CREATE DOMAIN "s"."amount" AS int4 DEFAULT 1 CONSTRAINT "amount_range" CHECK (VALUE > 0);
CREATE TABLE "s"."diary" (
    "m" mood DEFAULT 'sad'::mood
);
CREATE MATERIALIZED VIEW "s"."totals" AS SELECT m
FROM diary;
CREATE INDEX "totals_m" ON "s"."totals" ("m");
