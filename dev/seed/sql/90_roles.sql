-- A limited login, for trying permission errors: password `readonly`. It can read the shop and
-- support schemas, sees only unclosed tickets, and has no access to hr.
CREATE ROLE seed_readonly LOGIN PASSWORD 'readonly';
GRANT CONNECT ON DATABASE shopdb TO seed_readonly;
GRANT USAGE ON SCHEMA shop, support TO seed_readonly;
GRANT SELECT ON ALL TABLES IN SCHEMA shop, support TO seed_readonly;
ALTER TABLE support.ticket ENABLE ROW LEVEL SECURITY;
CREATE POLICY unclosed_only ON support.ticket FOR SELECT TO seed_readonly USING (state <> 'closed');

DROP SCHEMA seed CASCADE;
ANALYZE;
