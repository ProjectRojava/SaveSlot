-- A second database to exercise per-database metadata sessions (run against the server, not a db).
select 'create database saveslot_two' where not exists (select from pg_database where datname = 'saveslot_two')\gexec
