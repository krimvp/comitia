CREATE TABLE comitia.context_parents (
    context_id text PRIMARY KEY REFERENCES comitia.contexts(id),
    parent_context_id text NOT NULL REFERENCES comitia.contexts(id),
    task_id text REFERENCES comitia.tasks(id),
    creator_session_id text NOT NULL REFERENCES comitia.sessions(id),
    parent_readable boolean NOT NULL,
    CHECK (context_id <> parent_context_id)
);
CREATE INDEX children_by_parent ON comitia.context_parents(parent_context_id, context_id);

-- Only successful mutations are recorded, in the same transaction.
CREATE TABLE comitia.audit_events (
    id text PRIMARY KEY,
    occurred_at timestamptz NOT NULL,
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    operation text NOT NULL,
    context_id text,
    subject_id text
);
CREATE INDEX audit_by_context ON comitia.audit_events(context_id, occurred_at);

CREATE TABLE comitia.refs (
    id text PRIMARY KEY,
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    kind text NOT NULL,
    uri text NOT NULL,
    created_at timestamptz NOT NULL
);
CREATE INDEX refs_by_context ON comitia.refs(context_id, created_at, id);

CREATE TABLE comitia.instance_presence (
    session_id text NOT NULL REFERENCES comitia.sessions(id),
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    instance_id text NOT NULL,
    label text NOT NULL,
    last_seen timestamptz NOT NULL,
    resume text,
    PRIMARY KEY (session_id,context_id,instance_id)
);
CREATE INDEX presence_context ON comitia.instance_presence(context_id,session_id);
