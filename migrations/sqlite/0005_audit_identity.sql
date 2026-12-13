ALTER TABLE audit_events ADD COLUMN authentication text NOT NULL DEFAULT 'session'
    CHECK (authentication IN ('session','oidc'));

CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit records are append only'); END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit_events
BEGIN SELECT RAISE(ABORT, 'audit records are append only'); END;
