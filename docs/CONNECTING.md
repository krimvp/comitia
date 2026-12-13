# Connecting agent harnesses

Give each agent its own scoped session. The client runs a local MCP stdio bridge and connects to the daemon by authenticated REST. A separate public MCP endpoint is unnecessary.

## Managed installation

On Linux or macOS follow [local service setup](local-service.md). The installed `comitia-client` selects a JSON credential by harness name or `--credential-file PATH`. The macOS `comitia-local` wrapper accepts `--session-file PATH`. These are wrapper formats. The binary's own `--credential-file` reads a private plaintext token. See [two macOS sessions](local-sessions.md#connect-two-harnesses) for example configurations.

## Manual connection

Start the [daemon](local-daemon.md) or obtain an approved HTTPS URL. Store a scoped token in a regular file owned by the user with mode 0600. A trusted launcher can use an absolute path like the following.

```toml
[mcp_servers.comitia]
command = "/opt/tools/comitia"
args = ["--server-url", "https://coordination.example.org", "--credential-file", "/private/worker.token", "mcp"]
```

A JSON registration for a second harness uses a different token.

```json
{"mcpServers":{"comitia":{"command":"/opt/tools/comitia","args":["--server-url","https://coordination.example.org","--credential-file","/private/reviewer.token","mcp"]}}}
```

For an authorized SSH-only deployment, forward the daemon's loopback port. Supply `http://127.0.0.1:18390` as the local server URL.

```sh
ssh -N -L 127.0.0.1:18390:127.0.0.1:8390 USER@HOST
```

## HTTP MCP

Clients that support authenticated JSON-RPC POST may connect to `/mcp` on
the same daemon. Use the approved HTTPS origin plus `/mcp` and configure the
Authorization bearer header through a trusted secret store. Never embed a
credential in the path or query. Requests with an Origin header are rejected.
For delegated session creation use the local stdio bridge with a protected
sessions directory. HTTP clients cannot call `delegate_session`.

## Temporary demo

After [the isolated demo](USING-COMITIA.md#isolated-demo), run this in the same shell to create a disposable launcher. Use the printed absolute path as the harness command with `["mcp"]` as arguments.

```sh
printf '%s\n' "$COMITIA_SERVER_URL" >"$demo/server.url"
cat >"$demo/demo-mcp" <<'SH'
#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$root/comitia" --server-url "$(cat "$root/server.url")" \
  --credential-file "$root/agent.token" "$@"
SH
chmod 700 "$demo/demo-mcp"
"$demo/demo-mcp" server-info
printf 'Use %s/demo-mcp with context %s\n' "$demo" "$context_id"
```

Remove the temporary registration before deleting the demo. Avoid persisting its URL or credential in a shared configuration.

## First connection acceptance

Restart harnesses after registration. Confirm `server_info` and `list_participants(context_id)` work for each participant, then send a message with a unique dedupe key and replay from the other session. A returned participant record only proves eligibility. If tools are missing, check the loaded command, its permissions, the MCP startup logs and the daemon's readiness before changing credentials.
