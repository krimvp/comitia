-- A custom dump restores keys and foreign keys after data. The migration
-- ledger and every required column can be intact while this phase is missing.
-- Keep these requirements versioned so older stores remain upgradeable.
WITH required(since, relation, primary_columns, foreign_keys, checks) AS (
    VALUES
        (1, '_sqlx_migrations', 'version', 0, 0),
        (1, 'principals', 'id', 0, 0),
        (1, 'sessions', 'id', 2, 0),
        (1, 'workspaces', 'id', 0, 0),
        (1, 'contexts', 'id', 1, 0),
        (1, 'grants', 'id', 4, 1),
        (2, 'context_archives', 'context_id', 1, 0),
        (2, 'context_creators', 'context_id', 3, 0),
        (3, 'tasks', 'id', 2, 3),
        (3, 'task_mutation_receipts', 'session_id, operation_id', 1, 0),
        (3, 'messages', 'id', 3, 2),
        (3, 'acks', 'session_id, context_id, instance_id', 2, 1),
        (4, 'context_parents', 'context_id', 4, 1),
        (4, 'audit_events', 'id', 1, CASE WHEN $1 >= 5 THEN 1 ELSE 0 END),
        (6, 'federated_users', 'session_id', 1, 0),
        (6, 'federated_presence', 'session_id, context_id', 2, 0),
        (7, 'agents', 'session_id', 2, 2),
        (4, 'refs', 'id', 1, 0),
        (4, 'instance_presence', 'session_id, context_id, instance_id', 2, 0)
), required_keys(since, relation, definition) AS (
    SELECT since, relation, 'PRIMARY KEY (' || primary_columns || ')' FROM required
    UNION ALL VALUES
        (6, 'federated_users', 'UNIQUE (issuer, subject)'),
        (7, 'agents', 'UNIQUE (name)'),
        (7, 'agents', 'UNIQUE (token_hash)'),
        (7, 'agents', 'UNIQUE (issuer, subject)'),
        (7, 'agents', 'UNIQUE (issuer, client_id)'),
        (1, 'sessions', 'UNIQUE (token_hash)'),
        (3, 'messages', 'UNIQUE (context_id, session_id, instance_id, dedupe_key)'),
        (3, 'messages', 'UNIQUE (context_id, seq)')
), installed AS (
    SELECT t.relname, c.oid, c.contype, c.conindid
    FROM pg_catalog.pg_constraint c
    JOIN pg_catalog.pg_class t ON t.oid = c.conrelid
    WHERE t.relnamespace = 'comitia'::regnamespace
      AND t.relkind = 'r' AND c.convalidated
)
SELECT NOT EXISTS (
    SELECT FROM required_keys k
    WHERE k.since <= $1 AND NOT EXISTS (
        SELECT FROM installed i JOIN pg_catalog.pg_index x ON x.indexrelid = i.conindid
        WHERE i.relname = k.relation AND i.contype IN ('p', 'u')
          AND x.indisvalid AND x.indisready AND x.indisunique
          AND pg_catalog.pg_get_constraintdef(i.oid) = k.definition
    )
) AND NOT EXISTS (
    SELECT FROM required r
    WHERE r.since <= $1 AND (
        (SELECT count(*) FROM installed WHERE relname = r.relation AND contype = 'f') < r.foreign_keys
        OR (SELECT count(*) FROM installed WHERE relname = r.relation AND contype = 'c') < r.checks
    )
)
