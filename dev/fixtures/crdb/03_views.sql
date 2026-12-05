DROP VIEW IF EXISTS types_view;
CREATE VIEW types_view AS SELECT id, t, ts FROM types_demo WHERE b IS NOT NULL;
