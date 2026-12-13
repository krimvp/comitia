-- Production service logins must match the DML permissions in deploy/rust/grants.sql.
-- Test effective column grants too. A table-level denial alone is insufficient.
WITH required(name, mutable) AS (
    VALUES
        ('_sqlx_migrations', ''), ('principals', ''), ('workspaces', ''), ('contexts', ''),
        ('sessions', 'revoked_at'), ('grants', 'revoked_at'), ('context_archives', ''),
        ('context_creators', ''), ('context_parents', ''), ('task_mutation_receipts', ''),
        ('federated_users', ''), ('federated_presence', 'expires_at'),
        ('agents', 'owner,subject,token_hash,status,generation,synced,action,valid_after,requested_by,updated_at'),
        ('messages', ''), ('audit_events', ''), ('refs', ''),
        ('instance_presence', 'label,last_seen,resume'),
        ('acks', 'seq,updated_at'),
        ('tasks', 'status,outcome_reason,lease_owner_session_id,lease_instance,lease_label,lease_version,lease_expires_at,lease_token_hash,updated_at')
), relations AS (
    SELECT name, string_to_array(mutable, ',') AS editable, ('comitia.' || name)::regclass AS id
    FROM required
)
SELECT NOT EXISTS (
    SELECT FROM pg_catalog.pg_roles
    WHERE pg_has_role(oid, 'MEMBER') AND
        (rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls
         OR rolname IN ('pg_read_server_files', 'pg_write_server_files', 'pg_execute_server_program'))
)
AND NOT has_database_privilege(current_database(), 'CREATE')
AND NOT has_schema_privilege('comitia', 'CREATE')
AND NOT EXISTS (
    SELECT FROM pg_catalog.pg_namespace WHERE nspname = 'comitia' AND pg_has_role(nspowner, 'MEMBER')
)
AND NOT EXISTS (
    SELECT FROM pg_catalog.pg_class WHERE relnamespace = 'comitia'::regnamespace
        AND pg_has_role(relowner, 'MEMBER')
)
AND NOT EXISTS (
    SELECT FROM relations r
    WHERE NOT has_table_privilege(r.id, 'SELECT')
       OR has_table_privilege(r.id, 'TRUNCATE,TRIGGER,REFERENCES,UPDATE')
       OR has_table_privilege(r.id, 'DELETE') <> (name = 'instance_presence')
       OR has_table_privilege(r.id, 'INSERT') <> (name <> '_sqlx_migrations')
       OR (name = '_sqlx_migrations' AND has_any_column_privilege(r.id, 'INSERT'))
       OR EXISTS (
           SELECT FROM pg_catalog.pg_attribute a
           WHERE a.attrelid = r.id AND a.attnum > 0 AND NOT a.attisdropped
             AND has_column_privilege(r.id, a.attnum, 'UPDATE') <> (a.attname = ANY(r.editable))
       )
)
