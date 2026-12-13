-- An agent keeps one stable session across credential rotations. The runtime
-- may update its lifecycle and provisioning progress, but never its identity.
CREATE TABLE comitia.agents (
    session_id text NOT NULL PRIMARY KEY REFERENCES comitia.sessions(id),
    name text NOT NULL UNIQUE,
    owner text NOT NULL,
    mode text NOT NULL CHECK (mode IN ('native', 'external', 'managed')),
    issuer text,
    subject text,
    client_id text,
    token_hash text UNIQUE,
    status text NOT NULL CHECK (status IN ('active', 'disabled', 'retired')),
    generation bigint NOT NULL,
    synced bigint NOT NULL,
    action text NOT NULL,
    valid_after bigint NOT NULL,
    requested_by text NOT NULL REFERENCES comitia.sessions(id),
    updated_at timestamptz NOT NULL,
    UNIQUE (issuer, subject),
    UNIQUE (issuer, client_id)
);
