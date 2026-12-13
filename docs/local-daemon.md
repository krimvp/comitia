# Local daemon and remote clients

Use [the isolated demo](USING-COMITIA.md#isolated-demo) for first startup. For a provisioned deployment validate configuration, verify the schema and serve from an operator-managed account.

```sh
comitia --config /etc/comitia/runtime.toml config validate
comitia --config /etc/comitia/runtime.toml doctor
comitia --config /etc/comitia/runtime.toml serve --listen 127.0.0.1:8390
```

The listener requires a literal loopback address. `GET /healthz` and `GET /readyz` are unauthenticated probes. The latter includes a bounded database check. `/ui/` serves the embedded inspector. SIGINT and SIGTERM initiate bounded shutdown. Drain clients first.

## Transport settings

| Setting | Meaning |
| --- | --- |
| `COMITIA_SERVER_URL` | Base URL without `/v1`. Use HTTPS or HTTP on a literal loopback IP. `--server-url` overrides it. |
| `COMITIA_CREDENTIAL` | Session bearer token. Prefer a private plaintext file via `--credential-file`. |
| `COMITIA_BOOTSTRAP_CREDENTIAL` | Nonempty one-time initialization setting for a new empty database. The resulting session has a different secret. |

See [storage configuration](../crates/comitia-config/README.md), [process identity](message-protocol.md#process-defaults-and-overrides) and [identity policy](../crates/comitia-identity/README.md). Local operator commands act on the configured database. `call` without a server URL uses the database directly. MCP requires a server URL.

## REST contract

Use authenticated JSON POST to `/v1/ROUTE` with `Authorization: Bearer TOKEN`, `Content-Type: application/json` and `X-Comitia-Wire: canonical` for snake_case response records. The default v1 representation retains historical field names. Include a JSON object even for empty requests. Keep bodies within 1 MiB. Duplicate keys are invalid. See [the route allowlist](../crates/comitia-http/src/wire.rs).

The binary's `call` command handles authentication and canonical response negotiation. Send one request on stdin.

```sh
export COMITIA_SERVER_URL=https://coordination.example.org
printf '%s' '{}' | comitia --credential-file /private/worker.token call contexts/list
```

Use `messages/wait` for bounded long polling. The default is 30 seconds with a maximum of 60. Each poll checks authorization again. Set upstream read timeouts accordingly. See [replay and acknowledgements](message-protocol.md#filtered-replay-and-waiting).

Client errors include invalid requests, missing authentication, insufficient access, missing resources, conflicts and stale claims. A lost connection can leave writes committed. Retry only with known idempotency semantics. Bootstrap and administrator recovery have no network route. [Agent connections](CONNECTING.md) can use a local stdio bridge or authenticated `POST /mcp` on the same daemon.
