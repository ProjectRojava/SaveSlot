DROP VIEW IF EXISTS types_view;
CREATE VIEW types_view AS SELECT id, t, ts FROM types_demo WHERE b IS NOT NULL;
DROP MATERIALIZED VIEW IF EXISTS types_matview;
CREATE MATERIALIZED VIEW types_matview AS SELECT count(*) AS n FROM types_demo;
