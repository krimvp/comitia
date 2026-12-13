# Run Comitia with Docker Compose

Use Docker with Compose and Linux containers. Run these commands from the
repository root in a private terminal. The first build downloads Rust and
compiles Comitia. Later starts reuse the image.

```sh
docker compose up --build --wait
docker compose exec comitia cat /data/local/owner.token
```

Open [the inspector](http://127.0.0.1:8392/ui/). Paste the token and choose
**Open inspector**. In **Review**, select **Message list** to read the welcome
message. Use [Manage access](../../../docs/inspector.md#invite-a-human-reviewer)
to invite a reviewer. Keep the owner token private. It grants administrator
access for 30 days.

## Stop and restart

| Goal | Command |
| --- | --- |
| Stop and keep your data | `docker compose down` |
| Start again | `docker compose up --wait` |
| Check service health | `docker compose ps` |
| Read service logs | `docker compose logs comitia` |
| Use another port | `COMITIA_LOCAL_PORT=8393 docker compose up --wait` |

SQLite and the token share a named Docker volume. Restarting keeps both
and preserves the original expiry. For a fresh trial after expiry,
**`docker compose down --volumes` deletes all local trial data**. Then
repeat the first two commands.

## Scope

The proxy publishes HTTP on IPv4 loopback. The API uses the same port
at `/v1/` and [MCP](../../../crates/comitia-http/MCP.md) at `/mcp`.
Run agents separately. Anyone with Docker access can read the volume.

Use disposable data. This source build skips production packaging and
automatic upgrades. For a shared service, follow the
[enterprise guide](../enterprise.md) or [PostgreSQL pilot](../quickstart.md).
