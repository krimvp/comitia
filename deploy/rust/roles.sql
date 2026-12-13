-- Run once as DBA on a NEW, DEDICATED database, before db migrate.
-- Provision both passwords separately through the organization's secret manager.
\set ON_ERROR_STOP on
BEGIN;
SELECT current_database() AS database \gset
CREATE ROLE comitia_migrator LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE ROLE comitia_runtime LOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
REVOKE ALL ON DATABASE :"database" FROM PUBLIC;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT CONNECT, CREATE ON DATABASE :"database" TO comitia_migrator;
GRANT CONNECT ON DATABASE :"database" TO comitia_runtime;
CREATE SCHEMA comitia AUTHORIZATION comitia_migrator;
COMMIT;
