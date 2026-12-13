-- Apply as the schema owner after each successful migration.
\set ON_ERROR_STOP on
BEGIN;
REVOKE ALL ON SCHEMA comitia FROM PUBLIC, comitia_runtime;
REVOKE ALL ON ALL TABLES IN SCHEMA comitia FROM PUBLIC, comitia_runtime;
GRANT USAGE ON SCHEMA comitia TO comitia_runtime;
GRANT SELECT ON comitia._sqlx_migrations TO comitia_runtime;
GRANT SELECT, INSERT, DELETE ON comitia.instance_presence TO comitia_runtime;
GRANT UPDATE (label, last_seen, resume) ON comitia.instance_presence TO comitia_runtime;
GRANT SELECT, INSERT ON
    comitia.agents, comitia.federated_users, comitia.federated_presence,
    comitia.principals, comitia.sessions, comitia.workspaces, comitia.contexts,
    comitia.grants, comitia.context_archives, comitia.context_creators,
    comitia.context_parents, comitia.tasks, comitia.task_mutation_receipts,
    comitia.messages, comitia.acks, comitia.audit_events, comitia.refs
TO comitia_runtime;
GRANT UPDATE (owner, subject, token_hash, status, generation, synced,
              action, valid_after, requested_by, updated_at)
    ON comitia.agents TO comitia_runtime;
GRANT UPDATE (expires_at) ON comitia.federated_presence TO comitia_runtime;
GRANT UPDATE (revoked_at) ON comitia.sessions, comitia.grants TO comitia_runtime;
GRANT UPDATE (seq, updated_at) ON comitia.acks TO comitia_runtime;
GRANT UPDATE (status, outcome_reason, lease_owner_session_id, lease_instance,
              lease_label, lease_version, lease_expires_at, lease_token_hash, updated_at)
    ON comitia.tasks TO comitia_runtime;
COMMIT;
