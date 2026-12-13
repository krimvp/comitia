-- Foundation for importing legacy identity and grant records. A context grant
-- references its ancestor by ID, even across a parent and child context.
CREATE TABLE principals (
    id text PRIMARY KEY,
    name text NOT NULL,
    admin integer NOT NULL DEFAULT false,
    created_at text NOT NULL
);

CREATE TABLE sessions (
    id text PRIMARY KEY,
    principal_id text NOT NULL REFERENCES principals(id),
    parent_id text REFERENCES sessions(id),
    token_hash text NOT NULL UNIQUE,
    expires_at text NOT NULL,
    revoked_at text,
    created_at text NOT NULL
);
CREATE INDEX sessions_parent ON sessions(parent_id);

CREATE TABLE workspaces (
    id text PRIMARY KEY,
    name text NOT NULL,
    created_at text NOT NULL
);

CREATE TABLE contexts (
    id text PRIMARY KEY,
    workspace_id text NOT NULL REFERENCES workspaces(id),
    name text NOT NULL,
    created_at text NOT NULL
);

CREATE TABLE grants (
    id text PRIMARY KEY,
    session_id text NOT NULL REFERENCES sessions(id),
    context_id text NOT NULL REFERENCES contexts(id),
    parent_grant_id text REFERENCES grants(id),
    issuer_session_id text NOT NULL REFERENCES sessions(id),
    -- Normal permissions use the low six bits. An administrator can issue
    -- the separate facilitator role (read plus guidance) only as a unit.
    permissions integer NOT NULL CHECK (
        permissions BETWEEN 1 AND 63 OR permissions = (1 | (1 << 30))
    ),
    expires_at text NOT NULL,
    revoked_at text,
    created_at text NOT NULL
);
CREATE INDEX grants_lookup ON grants(session_id, context_id);
CREATE INDEX grants_context_sessions ON grants(context_id, session_id);
CREATE INDEX grants_parent ON grants(parent_grant_id);
