# Enterprise rollout

Use a separate staging database. Promote the same image digest you tested.

| Step | Acceptance check |
| --- | --- |
| Package | Verify the signed image, chart and client release before installation. |
| Identity | Sign in with a company account. Test group access, a denied write, revocation and administrator recovery. |
| Upgrade | Stop writers, restore a backup in isolation and apply migrations. Check runtime rights. |
| Availability | Use external PostgreSQL. Race writes on two servers, stop one and check replay on the other. |
| Operations | Verify private routing, alert delivery, audit export and recovery from a missed backup. |
| Rollout | Test the chosen cluster, provider and failover under representative load. Record downtime and the restore point. |

Release approval requires evidence from the target environment. A chart render alone cannot verify the network or storage.

## Stage the service

1. [Verify the release](README.md#install-a-signed-release). Pin the image by digest.
   Use the matching chart, client and migration tools. If you have no signed
   release yet, [build one](README.md#publish-a-release).
2. [Provision dedicated PostgreSQL](README.md#database-provisioning) with
   verified TLS. Migrate once, grant runtime access and run `doctor`.
   Bootstrap the first owner offline on an empty store. Protect the owner
   credential and keep the principal ID for recovery.
3. [Prepare Secrets](helm/README.md#supply-credentials) and a private HTTPS
   route. Use [Helm](helm/README.md) or [Terraform](terraform/README.md).
   Adapt the [three-replica example](terraform/tests/enterprise.yaml).
   Replace all example addresses, names and digests. Enable only the
   controllers you run. Start with local administrator access.
4. [Create a conversation](../../crates/comitia-cli/README.md#create-a-conversation-on-your-server).
   Map its ID to an [identity provider group](../../crates/comitia-identity/README.md).
   Update the runtime Secret and restart all replicas with the same policy.
   Test both roles in the [inspector](../../docs/inspector.md).
5. Enable [telemetry and alerts](monitoring/README.md) and
   [scheduled backups](helm/README.md#scheduled-backups). Test a restore
   outside the cluster. Keep a second copy off site.

For each [schema upgrade](README.md#upgrade-external-postgresql), plan a
maintenance window. Measure how long it takes to drain all writers, back up
the store, migrate and check access. Reserve time to restore the previous
version. More application replicas cannot cover a database outage.

## Verify agent delivery

[Register a service account](../../crates/comitia-identity/agents.md)
for each workload. Test a read-only account, task claims, token renewal,
rotation and immediate cutoff. Keep provider administration separate.

[Check each MCP host](../../crates/comitia-http/MCP.md) on the same deployment.
Post guidance during a disconnect. Verify that the agent replays it after
reconnecting. Repeat with streaming disabled. Revoke a listener during a
wait and check that it receives no further messages.

## Preserve audit events

Give a separate login only database `CONNECT`, schema `USAGE` and `SELECT`
on `comitia.audit_events`. Configure a private libpq service named
`comitia_audit` with the server name, database, CA, login and password file.
Prepare a private directory on encrypted storage.

```sh
bash deploy/rust/export-audit.sh /private/drop
```

The [exporter](export-audit.sh) writes a full snapshot of audit metadata in
NDJSON and prints the new path on success. Protect user and conversation IDs.
Ship each snapshot to an independent store. Deduplicate by deployment and
event ID. Apply your retention and legal hold rules there. Schedule exports
and monitor space separately. The script never prunes records.

## Rehearse on a workstation

Use Docker, kind, kubectl, Helm 3, OpenSSL 3, Python 3.11+ and a matching
`target/release/comitia-rs`. Set `image` to an image digest the test node can pull.

```sh
python3 deploy/rust/test_cluster.py --image "$image"
```

The [test](test_cluster.py) creates a disposable cluster, installs the
[bundled pilot](quickstart.md), then connects two pods to its database.
It checks TLS, observer restrictions, retries, revocation, lease recovery
after pod loss and the backup job. It deletes the cluster on exit.
Port forwarding bypasses the gateway and network policy. Test those paths,
node loss and database failover again in staging.
