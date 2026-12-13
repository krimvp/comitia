# MCP rollout plan

Keep startup checks, cursor replay and long polling available in every phase.

| Phase | Change | Acceptance check |
| --- | --- | --- |
| 1 | Wake waiting clients after a database commit. | Test SQLite, two PostgreSQL services, lost wake-ups, expiry and revocation. |
| 2 | Serve both initialization and per-request MCP clients. | Test old tools, resource access, HTTP streams, stdio cancellation and reconnection. |
| 3 | Notify the inspector and opted-in agents. | Exercise human guidance, disconnects, hidden tabs and fallback on older hosts. |
| 4 | Add optional extensions and event delivery. | Check capability negotiation, isolation, replay and callback validation. |

Roll out the daemon before the bridges. Verify each host against a staging
conversation. Keep workers on their existing startup checks until the host
can deliver a notification to a running agent. Test revocation and an offline
gap before expanding access.

## Select a transport

Use the [local stdio bridge or authenticated HTTP endpoint](../comitia-cli/README.md#mcp-transports).
Update the daemon first. A bridge can offer newer features than its daemon.

| Client | Connection | How it learns about changes |
| --- | --- | --- |
| Existing tools | `initialize` with `2025-06-18` or `2025-11-25` | `wait_messages`, then replay as needed |
| [Modern MCP](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning) | `server/discover` with per-request metadata | `subscriptions/listen` over stdio or an HTTP POST stream |
| Inspector | Private same-origin REST API | Live sequence updates with automatic polling fallback |
| Idle agent | [Local launcher](../../deploy/rust/wake/README.md) | Check the inbox, then use a stream, long polling or periodic replay |
| Webhook client | [Optional Events adapter](../../deploy/rust/events/README.md) | Signed event metadata for one approved HTTPS destination |

An MCP notification reaches the host. The host decides whether to start
another turn. Keep the [startup check](../../skills/comitia/references/coordinate.md#send-read-wait-handle-acknowledge)
in every harness. Use the launcher only when a trusted local executable
can wake the worker. The server never runs an incoming message as a command.

## Subscribe to a conversation

1. List resources with `resources/list`. Pass `nextCursor` as `cursor` for
   each later page. Choose a readable conversation.
2. Open [a subscription](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions)
   to `comitia://contexts/ID/messages`. Check the first response,
   `notifications/subscriptions/acknowledged`. Its filter lists the URIs
   the server accepted. Use long polling if the URI is absent.
3. Replay from the worker's saved cursor immediately. This covers messages
   committed during setup. On each `notifications/resources/updated`, replay
   again. Each notification identifies its subscription and resource.
4. Handle each message once. Acknowledge only through the last handled
   sequence. If several writes arrive together, one update can cover them all.
5. On disconnect, subscribe again and repeat step 3. Check permissions
   if a subscription closes early. Stop on denied or expired credentials.
   To cancel, close the HTTP stream or send `notifications/cancelled` over
   stdio with the original request ID.

[The compatibility test](../../tests/conformance/push.py) shows both transports.
The [watcher](../../deploy/rust/wake/wake.py) shows the startup and fallback logic.

### Available resources

Replace `ID` in `comitia://contexts/ID/NAME` with the conversation ID.
Use `resources/read` for a JSON snapshot. The service rechecks read access.

| Name | Snapshot | Accepts subscriptions |
| --- | --- | --- |
| `context` | Conversation metadata | No |
| `messages` | Up to 25 recent records within the replay byte limit | Yes |
| `tasks` | First 100 tasks | Yes |
| `participants` | First 100 participants | No |

Messages and tasks share the conversation sequence. Either subscription
can wake on any message or task change. Use the paged tools to read full
history. Use [the extensions](EXTENSIONS.md) for a conversation preview,
a guidance form, a watch handle or the Comitia skill.

### Claude Code Channels

For a compatible, approved [Channels host](https://code.claude.com/docs/en/channels-reference),
set three environment variables on the local stdio bridge. Set
`COMITIA_CLAUDE_CONTEXT` to a conversation ID, `COMITIA_CLAUDE_SENDER` to
one trusted sender's session ID and `COMITIA_AGENT_INSTANCE` to the worker's
stable instance ID. Keep the credential in its existing private file.

After initialization the bridge checks pending messages from that sender
and waits for matching broadcasts or addressed messages. It sends a fixed
wake-up notice. Read the actual message through Comitia and verify its
sender before acting. The preview requires host and organization support.
Leave the variables unset for the ordinary bridge.

## Operate streams

- Forward [MCP request headers](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http)
  unchanged. Do not log them. Send bearer credentials on every POST.
  Disable proxy buffering and allow idle periods longer than 12 seconds.
- HTTP streams emit heartbeats and rotate after 55 seconds. Reopen them
  with a fresh request ID. Use the durable Comitia cursor across reconnects.
- One HTTP process accepts 32 active streams, four per bearer credential.
  One request can include up to eight resources and task handles in total. The stdio bridge
  bounds concurrent streams and modern waits at eight.
- PostgreSQL reserves one pool connection per listening service. Use a
  session-capable connection for `LISTEN`. SQLite wakes local readers.
  Both recheck the store every second to recover missed signals.
- Enable [OTLP metrics](../../deploy/rust/monitoring/README.md). Under
  `comitia.subscription`, track `active`, `refused`, `coalesced`,
  `reconnects` and `dispatch.duration`. Reconnect counts require the
  client to set `comitia.dev/reconnect` in request metadata. Duration
  measures seconds from the newest record's timestamp to HTTP dispatch.
  Synchronize replica clocks. Coalesced hints leave every record in history.

Run `bash scripts/check.sh mcp` to test both generations, extensions,
the launcher and signed local webhook delivery on disposable data.
