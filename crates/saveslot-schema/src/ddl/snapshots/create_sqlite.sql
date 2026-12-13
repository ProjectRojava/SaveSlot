CREATE TABLE "s"."child" (
    "id" integer NOT NULL,
    "qty" integer DEFAULT 1,
    "Full Name" text COLLATE NOCASE NOT NULL,
    "twice" integer GENERATED ALWAYS AS (qty * 2) STORED,
    "parent_id" integer,
    PRIMARY KEY ("id"),
    CONSTRAINT "child_qty_key" UNIQUE ("qty"),
    CONSTRAINT "qty_positive" CHECK (qty > 0),
    CONSTRAINT "child_parent" FOREIGN KEY ("parent_id") REFERENCES "parent" (
        "id"
    ) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
);
CREATE UNIQUE INDEX "s"."child_name" ON "child" ((lower("Full Name")), "qty" DESC) WHERE qty > 0;
CREATE TABLE "s"."parent" (
    "id" integer NOT NULL,
    PRIMARY KEY ("id")
);
CREATE VIEW "s"."v" AS SELECT id FROM child WHERE qty > 0;
