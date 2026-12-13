-- Foundation for importing legacy identity and grant records. A context grant
-- references its ancestor by ID, even across a parent and child context.
CREATE TABLE comitia.principals (
    id text PRIMARY KEY,
    name text NOT NULL,
    admin boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL
);

CREATE TABLE comitia.sessions (
    id text PRIMARY KEY,
    principal_id text NOT NULL REFERENCES comitia.principals(id),
    parent_id text REFERENCES comitia.sessions(id),
    token_hash text NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL
);
CREATE INDEX sessions_parent ON comitia.sessions(parent_id);

CREATE TABLE comitia.workspaces (
    id text PRIMARY KEY,
    name text NOT NULL,
    created_at timestamptz NOT NULL
);

CREATE TABLE comitia.contexts (
    id text PRIMARY KEY,
    workspace_id text NOT NULL REFERENCES comitia.workspaces(id),
    name text NOT NULL,
    created_at timestamptz NOT NULL
);

CREATE TABLE comitia.grants (
    id text PRIMARY KEY,
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    parent_grant_id text REFERENCES comitia.grants(id),
    issuer_session_id text NOT NULL REFERENCES comitia.sessions(id),
    -- Normal permissions use the low six bits. An administrator can issue
    -- the separate facilitator role (read plus guidance) only as a unit.
    permissions integer NOT NULL CHECK (
        permissions BETWEEN 1 AND 63 OR permissions = (1 | (1 << 30))
    ),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL
);
CREATE INDEX grants_lookup ON comitia.grants(session_id, context_id);
CREATE INDEX grants_context_sessions ON comitia.grants(context_id, session_id);
CREATE INDEX grants_parent ON comitia.grants(parent_grant_id);
