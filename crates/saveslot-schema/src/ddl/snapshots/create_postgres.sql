CREATE SCHEMA "s";
CREATE SEQUENCE "s"."ids" AS bigint INCREMENT BY 1 MINVALUE 1 MAXVALUE 100 START WITH 1 CACHE 1 NO CYCLE;
CREATE TABLE "s"."child" (
    "id" integer GENERATED ALWAYS AS IDENTITY (
        INCREMENT BY 5 MINVALUE 1 MAXVALUE 1000 START WITH 10 CACHE 1
    ) NOT NULL,
    "qty" integer DEFAULT 1,
    "Full Name" text NOT NULL,
    "twice" integer GENERATED ALWAYS AS (qty * 2) STORED,
    "parent_id" integer,
    CONSTRAINT "child_pkey" PRIMARY KEY ("id"),
    CONSTRAINT "child_qty_key" UNIQUE ("qty"),
    CONSTRAINT "qty_positive" CHECK (qty > 0)
);
CREATE UNIQUE INDEX "child_name" ON "s"."child" ((lower("Full Name")), "qty" DESC) INCLUDE (
    "parent_id"
) WHERE qty > 0;
ALTER TABLE "s"."child" ENABLE ROW LEVEL SECURITY;
COMMENT ON COLUMN "s"."child"."Full Name" IS 'it''s a name';
COMMENT ON COLUMN "s"."child"."parent_id" IS E'a \\ b';
COMMENT ON TABLE "s"."child" IS 'children';
CREATE TABLE "s"."parent" (
    "id" integer NOT NULL,
    CONSTRAINT "parent_pkey" PRIMARY KEY ("id")
);
ALTER TABLE "s"."child" ADD CONSTRAINT "child_parent" FOREIGN KEY (
    "parent_id"
) REFERENCES "s"."parent" ("id") ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED;
CREATE VIEW "s"."v" AS SELECT id
FROM child
WHERE qty > 0;
ALTER SEQUENCE "s"."ids" OWNED BY "s"."parent"."id";
