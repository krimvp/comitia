# Deliver signed webhooks

Run this optional adapter beside one Comitia daemon. It serves one account,
one conversation and one preapproved HTTPS callback. Leave it off unless
your client supports the [MCP Events webhook profile](https://developers.openai.com/plugins/build/mcp-events).
The [extension](https://github.com/modelcontextprotocol/ext-events/blob/main/docs/design-sketch-proposal.md)
is still a draft. The adapter uses the ChatGPT profile for callback errors
and idempotent unsubscribe.

## Prepare a private directory

Use Linux with Python 3.11+ and a daemon that supports `contexts/changes`.
Give the adapter its own user and encrypted storage. Use mode `0700` for
the directory and `0600` for each file. The adapter user must own them.

| File | Contents |
| --- | --- |
| `observer.token` | [Assign an observer](../../../docs/shared-server.md#managing-access-in-the-inspector) and save the CLI JSON or raw credential here. Keep the owner credential separate. |
| `client.token` | Separate random bearer token for this one client. Use 32 random bytes encoded as hex. |
| `events.toml` | Use the example below. Protect the callback URL like a secret. |

```toml
daemon_port = 8390
context_id = "0123456789abcdef0123456789abcdef"
callback = "https://receiver.example.org/notify"
```

The client must supply that exact URL. Use a DNS hostname with public IPv4
addresses, port 443 and a fixed path. Redirects, query strings and dynamic
destinations are unsupported. Restrict outbound access at the gateway too.

## Start and verify

```sh
python3 deploy/rust/events/events.py /private/events
```

The adapter checks the observer at startup. Run one copy under a supervisor.
Route a private HTTPS endpoint to `127.0.0.1:8391/mcp`. Override the port
with `--port`. Limit rates, body size and deadlines at the proxy. Preserve
`Origin` and exclude headers, URLs and bodies from logs. Never expose the
loopback server directly.

Connect with the client token. For `2026-07-28`, use `server/discover` and
[per-request metadata](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http).
Older clients can initialize with `2025-03-26`, `2025-06-18` or `2025-11-25`. Check
`events/list` for `message.created`. Subscribe with the conversation's
`context_id` and a webhook delivery. The receiver must verify the signed
challenge and echo it. Lease renewals are skipped. Other messages and task changes send only IDs, time and
sequence. The authorized client can request content with `get_message`.
Test `events/unsubscribe`, revocation and reconnection before rollout.

## Operate

- Verify [Standard Webhooks](https://github.com/standard-webhooks/standard-webhooks/blob/main/spec/standard-webhooks.md) signatures and timestamp freshness. Deduplicate by event ID. Acknowledge only after durable receipt.
- Refresh before `refreshBefore`. Each term lasts at most one hour. Replacing the signing secret enables both signatures for one minute. Renew the Comitia observer separately. A new session requires a fresh subscription.
- Protect `delivery.db`. It stores signing keys and the delivery cursor. The adapter resumes after restart independently of agent acknowledgements. A new subscription without a cursor starts at the latest sequence. On `truncated`, reconcile from Comitia history. Initial catch-up covers at most 1,000 records and may be shorter with `maxAgeMs`.
- Check stderr for delivery failures. The worker retries transient failures up to seven times. HTTP 410 and 413 skip one occurrence. Other permanent failures and exhausted retries stop delivery. Resubscribe with the last saved cursor.
- This profile sends single events. It excludes batching, control events, polling and streaming through the adapter. Use the daemon directly for [MCP streams and long polling](../../../crates/comitia-http/MCP.md).

After building the debug binary, run `python3 deploy/rust/events/test_events.py`.
The tests use OpenSSL and a disposable local receiver.
