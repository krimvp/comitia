-- Existing top-level conversations have neither a creator grant nor an
-- explicit archive record. Adding these relations leaves those rows intact.
CREATE TABLE context_archives (
    context_id text PRIMARY KEY REFERENCES contexts(id),
    archived_at text NOT NULL
);
CREATE TABLE context_creators (
    context_id text PRIMARY KEY REFERENCES contexts(id),
    creator_grant_id text NOT NULL REFERENCES grants(id),
    creating_grant_id text NOT NULL REFERENCES grants(id)
);
CREATE INDEX context_creators_grant ON context_creators(creating_grant_id);
