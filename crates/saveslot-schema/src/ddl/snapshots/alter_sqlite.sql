[Before] PRAGMA foreign_keys = off;
DROP VIEW "s"."v";
-- Rebuild s.child, step 1 of 4: create the new table
CREATE TABLE "s"."saveslot_new_child" (
    "id" integer NOT NULL,
    "qty" bigint DEFAULT 2 NOT NULL,
    "Full Name" text COLLATE NOCASE NOT NULL,
    "parent_id" integer,
    "note" text,
    PRIMARY KEY ("id"),
    CONSTRAINT "child_qty_key" UNIQUE ("qty"),
    CONSTRAINT "child_parent" FOREIGN KEY ("parent_id") REFERENCES "parent" (
        "id"
    ) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
);
-- Rebuild s.child, step 2 of 4: copy the rows
INSERT INTO "s"."saveslot_new_child" ("id", "qty", "Full Name", "parent_id")
SELECT "id", "qty", "Full Name", "parent_id"
FROM "s"."child";
[destructive: column twice and its data are deleted; NOT NULL on qty fails if it holds NULLs] -- Rebuild s.child, step 3 of 4: drop the old table
DROP TABLE "s"."child";
-- Rebuild s.child, step 4 of 4: give the new table its name
ALTER TABLE "s"."saveslot_new_child" RENAME TO "child";
CREATE INDEX "s"."child_note" ON "child" ("note");
CREATE VIEW "s"."v" AS SELECT id FROM child;
PRAGMA "s".foreign_key_check("child");
[After] PRAGMA foreign_keys = on;
