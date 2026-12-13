# Run Comitia with Docker Compose

Use Docker with Compose and Linux containers. Run these commands from the
repository root in a private terminal. The first build downloads Rust and
compiles Comitia. Later starts reuse the image. Pick one database.

To [show company sign-in with Keycloak](sso/README.md), run
`bash scripts/sso-demo.sh`. This separate SQLite trial includes three users and two agents.

## SQLite

Choose this for the smallest setup.

```sh
docker compose up --build --wait
docker compose exec comitia cat /data/local/owner.token
```

## Bundled PostgreSQL

Choose this to test PostgreSQL 17 with separate migration and application
roles. Stop the SQLite stack first if it uses the same port.

```sh
docker compose -f compose.postgres.yaml up --build --wait
docker compose -f compose.postgres.yaml exec comitia cat /data/local/owner.token
```

The first start creates the database, generates passwords, runs migrations
and grants access. The setup job checks the schema and permissions before
each start. It exits when it finishes. PostgreSQL listens on loopback inside
the stack. Only the setup job shares the database's administrative socket.

## Open the inspector

Open [the inspector](http://127.0.0.1:8392/ui/). Paste the token and choose
**Open inspector**. In **Review**, select **Message list** to read the welcome
message. Use [Manage access](../../../docs/inspector.md#invite-a-human-reviewer)
to invite a reviewer. Keep the owner token private. It grants administrator
access for 30 days.

## Stop and restart

For PostgreSQL, use `docker compose -f compose.postgres.yaml` in place
of `docker compose` throughout. For example, stop the PostgreSQL stack
with `docker compose -f compose.postgres.yaml down`.

| Goal | Command |
| --- | --- |
| Stop and keep your data | `docker compose down` |
| Start again | `docker compose up --wait` |
| Check service health | `docker compose ps` |
| Read service logs | `docker compose logs comitia` |
| Use another port | `COMITIA_LOCAL_PORT=8393 docker compose up --wait` |

Each stack has its own volumes. Switching databases starts a separate
trial. Restarting keeps the conversations and the original token expiry.
Keep the volumes together.

**`docker compose down --volumes` deletes all data for the selected trial.**
Use this only to reset a disposable trial. Repeat the startup commands
to get a new token.

## Scope

The proxy publishes HTTP on IPv4 loopback. The API uses the same port
at `/v1/` and [MCP](../../../crates/comitia-http/MCP.md) at `/mcp`.
Run agents separately. Anyone with Docker access can read the volumes.

Use disposable data. This source build skips production packaging and
automatic upgrades. For a shared service, follow the
[enterprise guide](../enterprise.md) or [PostgreSQL pilot](../quickstart.md).
