-- A directory entry binds the same person to one revocable login.
-- Routing records let agents address recently authenticated users. They
-- confer no access. Each request must present a current signed token.
CREATE TABLE comitia.federated_users (
    session_id text PRIMARY KEY REFERENCES comitia.sessions(id),
    issuer text NOT NULL,
    subject text NOT NULL,
    UNIQUE (issuer, subject)
);
CREATE TABLE comitia.federated_presence (
    session_id text NOT NULL REFERENCES comitia.federated_users(session_id),
    context_id text NOT NULL REFERENCES comitia.contexts(id),
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (session_id, context_id)
);
CREATE INDEX federated_participants ON comitia.federated_presence(context_id, session_id);
