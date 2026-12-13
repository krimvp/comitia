CREATE TABLE comitia.tasks (
    id text PRIMARY KEY,
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    title text NOT NULL,
    body text NOT NULL,
    status text NOT NULL CHECK (status IN ('pending','leased','completed','failed','cancelled')),
    outcome_reason text NOT NULL DEFAULT '',
    lease_owner_session_id text REFERENCES comitia.sessions(id),
    lease_instance text NOT NULL DEFAULT '',
    lease_label text NOT NULL DEFAULT '',
    lease_version bigint NOT NULL DEFAULT 0 CHECK (lease_version >= 0),
    lease_expires_at timestamptz,
    lease_token_hash text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    CHECK ((status = 'leased' AND lease_owner_session_id IS NOT NULL AND lease_expires_at IS NOT NULL
            AND length(lease_token_hash) = 64 AND lease_version > 0) OR
           (status <> 'leased' AND lease_expires_at IS NULL AND lease_token_hash = ''))
);
CREATE INDEX tasks_in_context ON comitia.tasks(context_id, created_at, id);

CREATE TABLE comitia.task_mutation_receipts (
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    operation_id text NOT NULL,
    fingerprint text NOT NULL,
    result text NOT NULL,
    PRIMARY KEY (session_id, operation_id)
);

-- An empty instance_id keeps the original unscoped session namespace.
CREATE TABLE comitia.messages (
    id text PRIMARY KEY,
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    instance_id text NOT NULL DEFAULT '',
    instance_label text NOT NULL DEFAULT '',
    dedupe_key text NOT NULL,
    body text NOT NULL,
    seq bigint NOT NULL CHECK (seq > 0),
    created_at timestamptz NOT NULL,
    envelope text,
    attempt_task_id text REFERENCES comitia.tasks(id),
    attempt_version bigint,
    attempt_token_hash text,
    CHECK ((attempt_task_id IS NULL AND attempt_version IS NULL AND attempt_token_hash IS NULL) OR
           (attempt_task_id IS NOT NULL AND attempt_version IS NOT NULL AND attempt_version > 0
            AND attempt_token_hash IS NOT NULL AND length(attempt_token_hash) = 64)),
    UNIQUE (context_id, session_id, instance_id, dedupe_key),
    UNIQUE (context_id, seq)
);

CREATE TABLE comitia.acks (
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    instance_id text NOT NULL DEFAULT '',
    seq bigint NOT NULL CHECK (seq >= 0),
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (session_id, context_id, instance_id)
);
