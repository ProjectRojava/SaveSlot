CREATE SCHEMA "s";
CREATE EXTENSION "citext" WITH SCHEMA "s" VERSION '1.6';
CREATE TYPE "s"."mood" AS ENUM ('sad', 'happy');
CREATE TYPE "s"."pair" AS ("x" integer, "y" text);
CREATE TYPE "s"."span" AS RANGE (SUBTYPE = integer);
CREATE DOMAIN "s"."amount" AS integer DEFAULT 1 CONSTRAINT "amount_range" CHECK (VALUE > 0);
CREATE TABLE "s"."diary" (
    "m" mood DEFAULT 'sad'::mood
);
CREATE TABLE "s"."log" (
    "k" integer NOT NULL
) PARTITION BY LIST (k);
CREATE TABLE "s"."log_1" PARTITION OF "s"."log" FOR VALUES IN (1) WITH (fillfactor = 70) TABLESPACE "fast";
CREATE INDEX "log_1_own" ON "s"."log_1" ("k");
CREATE MATERIALIZED VIEW "s"."totals" AS SELECT m
FROM diary;
CREATE INDEX "totals_m" ON "s"."totals" ("m");
