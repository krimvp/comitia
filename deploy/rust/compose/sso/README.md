# Show single sign-on with Keycloak

Use Docker Compose with Linux containers and a free port 8443. From the
repository root, start the demo in a private terminal.

```sh
bash scripts/sso-demo.sh
```

The helper builds Comitia, starts [Keycloak](https://www.keycloak.org/getting-started/getting-started-docker)
and prints the certificate fingerprint and three generated passwords.
Keep the terminal off screen during the demo. To show the passwords again,
run `bash scripts/sso-demo.sh accounts` in a private terminal.

## Try three roles

1. Open [the local inspector](https://127.0.0.1:8443/ui/) on the Docker host.
   Use the exact address. The browser will warn about the local certificate.
   Check its SHA-256 fingerprint against the terminal before allowing an
   exception for this site. Stop if they differ.
2. Choose **Sign in with your organization**. Use **alice** and her
   generated password. Select **Message list** in **Review**.
3. In a separate browser profile, sign in as **bob**. Choose **Send guidance**,
   select **Everyone** and ask for another test. Watch Alice receive the
   message live. She has no send button.
4. Sign in as **casey** in a third profile. Keycloak accepts the password.
   Comitia shows **Sign-in failed** because Casey has no assigned group.

Reload Alice's page and choose sign-in again. Keycloak can reuse the
existing session. Disconnect clears Comitia's in-memory token. Close all
private windows before switching users if they share a browser profile.

## Try two agents

Keycloak issues separate two-minute access tokens to **review-worker**
and **audit-reader**. The worker can post and claim tasks in Review.
The reader can only read. Neither uses a person's password.

To see the registry, run `bash scripts/sso-demo.sh owner` in a private
terminal. Paste this local administrator credential into a separate
inspector window. Open **Review → Manage agents**. Check the two service
accounts, their owners and their roles.

To run a client on the Docker host, [build the CLI](../../../../CONTRIBUTING.md#build).
Choose a new private directory outside the repository.

```sh
bash scripts/sso-demo.sh agent review-worker "$HOME/comitia-worker"
target/debug/comitia-rs --agent-file "$HOME/comitia-worker/agent.json" context-list
```

Look for **Review**. To connect an MCP host, replace `context-list` with
`mcp`. Keep the file private. The helper also saves the local CA. It
prints no credentials. Use a separate directory for each agent.

Try **Add agent** with **Managed service account** and Reader. Refresh
until the pending notice clears. Pass its session ID in place of
`review-worker` to export its credentials. Disable it and repeat the
client command. It should fail. After rotation or re-enabling, export a
new file and restart the client. Remove old copies.

## Stop or reset

Run `bash scripts/sso-demo.sh down` to stop. The next start reuses the
realm, passwords and SQLite conversation. This stack has separate volumes
from the [other Compose demos](../README.md).

An older sign-in demo lacks the provisioner. To preserve it, stop it and
set `COMPOSE_PROJECT_NAME=comitia-sso-agents` in your shell before running
the helper commands. Keep using that name for the new trial.

**To delete the default trial**, run
`docker compose -f compose.sso.yaml -p comitia-sso down --volumes`.
This removes the database, users, passwords and certificates. Delete
exported files separately.

## How it works

The [realm](realm.json) requires PKCE and issues five-minute tokens for people. The [startup script](../start.sh) maps the reviewers group to
observer and the facilitators group to facilitator for **Review** alone.
The proxy exposes the inspector and sign-in on loopback. The Keycloak
admin console stays private.

The [worker](worker.py) reads pending changes and asks the [Keycloak
adapter](keycloak.py) to manage service accounts. It stores secrets in
a private volume. Comitia holds the service account IDs and permissions.
The adapter has broad client management rights inside this disposable
realm. Keep this setup local.

Use disposable data. This demo runs Keycloak in development mode and stores
demo passwords in a Docker volume. For company sign-in, configure your
[identity provider](../../../../crates/comitia-identity/README.md) with a
trusted HTTPS endpoint and follow the [rollout guide](../../enterprise.md).
