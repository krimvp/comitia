-- Existing top-level conversations have neither a creator grant nor an
-- explicit archive record. Adding these relations leaves those rows intact.
CREATE TABLE comitia.context_archives (
    context_id text PRIMARY KEY REFERENCES comitia.contexts(id),
    archived_at timestamptz NOT NULL
);
CREATE TABLE comitia.context_creators (
    context_id text PRIMARY KEY REFERENCES comitia.contexts(id),
    creator_grant_id text NOT NULL REFERENCES comitia.grants(id),
    creating_grant_id text NOT NULL REFERENCES comitia.grants(id)
);
CREATE INDEX context_creators_grant ON comitia.context_creators(creating_grant_id);
