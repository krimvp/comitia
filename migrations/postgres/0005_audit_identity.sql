ALTER TABLE comitia.audit_events ADD COLUMN authentication text NOT NULL DEFAULT 'session'
    CHECK (authentication IN ('session','oidc'));
