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

## Stop or reset

Run `bash scripts/sso-demo.sh down` to stop. The next start reuses the
realm, passwords and SQLite conversation. This stack has separate volumes
from the [other Compose demos](../README.md).

**To delete this trial**, run
`docker compose -f compose.sso.yaml -p comitia-sso down --volumes`.
This removes the database, users, passwords and certificates.

## How it works

The [realm](realm.json) requires PKCE and issues signed five-minute access
tokens. The [startup script](../start.sh) maps the reviewers group to
observer and the facilitators group to facilitator for **Review** alone.
The proxy exposes the inspector and sign-in on loopback. The Keycloak
admin console stays private.

Use disposable data. This demo runs Keycloak in development mode and stores
demo passwords in a Docker volume. For company sign-in, configure your
[identity provider](../../../../crates/comitia-identity/README.md) with a
trusted HTTPS endpoint and follow the [rollout guide](../../enterprise.md).
