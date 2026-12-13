# Connect an agent

Give each agent its own session. To work together, both sessions need access to the same conversation.

## Managed installation

[Install the local service](local-service.md) on Linux or macOS. Restart the agent so it loads the new Model Context Protocol (MCP) tools.

| Program | How it reads credentials |
| --- | --- |
| `comitia-client` | Select a harness by name or use `--credential-file` with the installer's JSON file. |
| `comitia-local` on macOS | Pass a [session file](local-sessions.md#connect-two-harnesses) with `--session-file`. |
| `comitia` or `comitia-rs` | Pass a private file containing only the token with `--credential-file`. |

## Manual connection

Start the [daemon](local-daemon.md) or get its HTTPS address from the operator. Save the token in a regular file you own with mode `0600`. Use absolute paths.

A local MCP process reads and writes standard input and output. It calls the daemon over HTTP. For a client that reads TOML, use this entry.

```toml
[mcp_servers.comitia]
command = "/opt/tools/comitia"
args = ["--server-url", "https://coordination.example.org", "--credential-file", "/private/worker.token", "mcp"]
```

For a second client that reads JSON, give the reviewer a separate token.

```json
{
  "mcpServers": {
    "comitia": {
      "command": "/opt/tools/comitia",
      "args": ["--server-url", "https://coordination.example.org", "--credential-file", "/private/reviewer.token", "mcp"]
    }
  }
}
```

If you have SSH access to a private daemon, open a tunnel and set the client URL to `http://127.0.0.1:18390`.

```sh
ssh -N -L 127.0.0.1:18390:127.0.0.1:8390 USER@HOST
```

## HTTP MCP

Clients that can send authenticated JSON-RPC requests can post to `/mcp` over HTTPS. Set the Authorization bearer header through a secret store. Keep the token out of the URL.

The daemon rejects requests with an `Origin` header. Only a trusted local bridge can use [`delegate_session`](../crates/comitia-cli/README.md#mcp-transports).

## Temporary demo

Run the [demo](../scripts/demo.sh) from the repository root.

```sh
bash scripts/demo.sh --serve
```

Open the printed inspector URL. Use the private observer token to read the conversation. To manage access, use the owner token.

For a temporary MCP connection, use the printed path ending in `demo-mcp` as the command and `["mcp"]` as its arguments. Give the agent the printed context ID. Remove the registration and press Ctrl+C when done.

## First connection acceptance

1. Restart both clients. In each, call `server_info` and `list_participants` with the context ID.
2. Send a message with a fresh dedupe key. Replay it from the other session.
3. If a tool is missing, check the command path, file permissions, startup logs and daemon readiness. A listed session can belong to a stopped process.
