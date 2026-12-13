CREATE TABLE context_parents (
    context_id text PRIMARY KEY REFERENCES contexts(id),
    parent_context_id text NOT NULL REFERENCES contexts(id),
    task_id text REFERENCES tasks(id),
    creator_session_id text NOT NULL REFERENCES sessions(id),
    parent_readable integer NOT NULL,
    CHECK (context_id <> parent_context_id)
);
CREATE INDEX children_by_parent ON context_parents(parent_context_id, context_id);

-- Only successful mutations are recorded, in the same transaction.
CREATE TABLE audit_events (
    id text PRIMARY KEY,
    occurred_at text NOT NULL,
    session_id text NOT NULL REFERENCES sessions(id),
    operation text NOT NULL,
    context_id text,
    subject_id text
);
CREATE INDEX audit_by_context ON audit_events(context_id, occurred_at);

CREATE TABLE refs (
    id text PRIMARY KEY,
    context_id text NOT NULL REFERENCES contexts(id),
    kind text NOT NULL,
    uri text NOT NULL,
    created_at text NOT NULL
);
CREATE INDEX refs_by_context ON refs(context_id, created_at, id);

CREATE TABLE instance_presence (
    session_id text NOT NULL REFERENCES sessions(id),
    context_id text NOT NULL REFERENCES contexts(id),
    instance_id text NOT NULL,
    label text NOT NULL,
    last_seen text NOT NULL,
    resume text,
    PRIMARY KEY (session_id,context_id,instance_id)
);
CREATE INDEX presence_context ON instance_presence(context_id,session_id);
