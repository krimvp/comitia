# Local daemon and remote clients

One daemon serves the HTTP API, the inspector and remote MCP clients.
Run the daemon on the database host or on a host that can reach PostgreSQL.
For a first run, try the [isolated demo](USING-COMITIA.md#isolated-demo).

## Start a configured service

Use the operator account and a [provisioned database](../deploy/rust/README.md).
Check the [configuration](../crates/comitia-config/README.md) and schema before you start.

```sh
comitia --config /etc/comitia/runtime.toml config validate
comitia --config /etc/comitia/runtime.toml doctor
comitia --config /etc/comitia/runtime.toml serve --listen 127.0.0.1:8390
```

The daemon accepts a literal loopback address. Put a [TLS proxy](shared-server.md)
on the same host for remote users. Drain traffic before sending SIGINT or SIGTERM.
The daemon gives active requests a limited time to finish.

| Path | What to check |
| --- | --- |
| `GET /healthz` | The process answers. |
| `GET /readyz` | The database answers within the deadline. |
| `/ui/` | The [inspector](inspector.md) loads. A session must have read access to see data. |

Both probes are public. Test a signed-in request separately.

## Transport settings

| Setting | Purpose |
| --- | --- |
| `COMITIA_SERVER_URL` | Base URL without `/v1`. Use HTTPS, or HTTP on a literal loopback IP. The `--server-url` flag takes precedence. |
| `COMITIA_CREDENTIAL` | Client bearer token. Prefer a private plain text token file with `--credential-file`. |
| `COMITIA_BOOTSTRAP_CREDENTIAL` | Set once to initialize an empty store. The owner receives a separate secret. |

Without a server URL, `call` opens the configured database directly.
The MCP bridge needs a server URL. [Connect agents](CONNECTING.md) through
stdio or authenticated `POST /mcp`. See [process identity](message-protocol.md#process-defaults-and-overrides)
and [token policy](../crates/comitia-identity/README.md).

## REST contract

The binary reads one JSON object from standard input. It supplies the headers
and asks for records with `snake_case` fields.

```sh
export COMITIA_SERVER_URL=https://coordination.example.org
printf '%s' '{}' | comitia --credential-file /private/worker.token call contexts/list
```

For a direct HTTP client, send `POST /v1/ROUTE` to an [allowed route](../crates/comitia-http/src/wire.rs).
Include `Authorization: Bearer TOKEN` and `Content-Type: application/json`.
Use `X-Comitia-Wire: canonical` for the same field names as `call`. The default
keeps the original v1 names. Send `{}` for an empty request. Limit the body to
1 MiB and use each key once.

Use [long polling](message-protocol.md#filtered-replay-and-waiting) with
`messages/wait`. The default wait is 30 seconds. The limit is 60 seconds.
Set proxy timeouts above the wait. The service rechecks access during each wait.

Check the request, session, grants, resource and current lease if a call fails.
A dropped connection can hide a successful write. Check the result before you
retry and reuse the operation key where supported. Bootstrap and administrator
recovery run locally.
