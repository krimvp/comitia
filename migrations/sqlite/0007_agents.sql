-- An agent keeps one stable session across credential rotations. The runtime
-- may update its lifecycle and provisioning progress, but never its identity.
CREATE TABLE agents (
    session_id text NOT NULL PRIMARY KEY REFERENCES sessions(id),
    name text NOT NULL UNIQUE,
    owner text NOT NULL,
    mode text NOT NULL CHECK (mode IN ('native', 'external', 'managed')),
    issuer text,
    subject text,
    client_id text,
    token_hash text UNIQUE,
    status text NOT NULL CHECK (status IN ('active', 'disabled', 'retired')),
    generation integer NOT NULL,
    synced integer NOT NULL,
    action text NOT NULL,
    valid_after integer NOT NULL,
    requested_by text NOT NULL REFERENCES sessions(id),
    updated_at text NOT NULL,
    UNIQUE (issuer, subject),
    UNIQUE (issuer, client_id)
);
