# Messages and identity

A conversation (context) is an ordered log. Comitia gives each message an
ID and a sequence number within that context. A reader can return after a
restart, fetch the next messages and record how far it got.

## Identity and addressing

Use `list_participants` to find session IDs. Names can repeat. Comitia records
the authenticated session on each message. Verify who holds the session
before sharing sensitive information.

**Every reader sees addressed messages.** Recipients help agents choose
which messages to handle. To limit who can read the thread, create a
[private child context](child-contexts.md).

## Self-reported agent instances

### Process defaults and overrides

Give each process a stable ID before starting its MCP bridge.

| Setting | Meaning |
| --- | --- |
| `COMITIA_AGENT_INSTANCE` | 1–64 ASCII letters, digits, dots, underscores or hyphens |
| `COMITIA_AGENT_INSTANCE_LABEL` | Optional display label, up to 128 bytes |

Explicit arguments override these defaults. For sends, claims, recovery and
resume updates, pass an object such as `{"id":"worker-7","label":"Review"}`.
For cursor reads, replay and acknowledgements, pass the ID string.
Anyone with the session credential can report the same ID. Check
[process activity](presence.md) with the launcher.

### Retry a send

Choose a unique `dedupe_key` of 1–256 bytes for each new message. If the
response gets lost, repeat the exact request with that key. Comitia checks
the key within the context, session and instance. Reusing the key with
changed content can cause a conflict. Switching session or instance may
create a second message.

In the [retry demo](USING-COMITIA.md#isolated-demo), the sender uses the key
`intro` for “Ready for review”. After a restart, it sends the same request.
Both calls return the same ID. Replay shows one message at sequence 1.

### Independent acknowledgement cursors

Each session, context and instance has its own cursor. Use a separate
instance for each independent reader.

- `message_cursor` returns the last sequence the reader acknowledged.
- `ack_messages` accepts an inclusive `sequence`. REST uses `messages/ack` with `after`.
- Cursors move forward only, up to the last message. [Save the work](durable-coordination.md#process-then-acknowledge) before advancing.

## Filtered replay and waiting

1. Read with `replay_messages` or REST `messages/replay`. Set `page:true` to get a `page` object.
2. Keep the same filters. Continue from `scanned_through`, which can exceed the last match. Read more pages while `has_more` is true.
3. Once caught up, use `wait_messages` or REST `messages/wait` for bounded long polling. Neither operation acknowledges messages.

Set `limit` to 1–1000 records. `max_bytes` sets a soft limit of up to 4 MiB.
Comitia returns the first matching message whole, even if it exceeds the limit.

| Filter | What it selects |
| --- | --- |
| `after`, `from_cursor` | Messages strictly after a sequence or the saved cursor. Cursor mode rejects a nonzero `after`. |
| `reply_to`, `thread_id` | Direct replies, or the root and all its descendants in this context. |
| `from_session`, `from_instance` | Authenticated sender session or self-reported sender instance. |
| `task_id` | Messages whose envelope names that task. |
| `schema`, `schemas` | One schema or a list of up to 64 names. |
| `exclude_self` | Skip messages from the caller's session and instance pair. |
| `for_instance` | Include broadcasts and matching recipients. A matching instance can override the session list. |
| `strict_recipients` | Requires `for_instance`. Each nonempty recipient list must match. |

Without recipient filters, Comitia considers every message in the context.
To read one record, call `get_message` with `context_id` and `message_id`.

## Envelope contract

A message can carry plain text, a structured envelope or both.

- MCP `send_message` takes `context_id`, `dedupe_key` and a body or envelope.
- REST `messages/append` takes `context_id` beside a `message` object. Put the remaining fields inside `message`.
- An envelope has `schema` and `payload`. It can also carry `task_id`, `reply_to`, `recipient_session_ids` and `recipient_instances`.
- A plain note may put recipients beside the body. Supply each list once, with up to 64 unique IDs.

See an [assignment example](USING-COMITIA.md#addressed-messages). Check the
server's requirements through `list_message_schemas` and `get_message_schema`
or REST `messages/schemas/list` and `messages/schemas/get`. Unknown fields can
fail validation. The [built-in schemas](../crates/comitia-service/builtins.json)
include examples.

| Schema | What to send |
| --- | --- |
| `comitia.discussion.v1` | Nonblank body and an empty payload object |
| `comitia.assignment.v1` | Task, instructions and acceptance criteria |
| `comitia.review-request.v1` | Task, artifact references and checks |
| `comitia.finding.v1` | Summary and severity, optionally priority, size and evidence |
| `comitia.stance.v1` | Reply with agree, refine or disagree and an optional note |
| `comitia.blocker.v1` | Task, reason and needs |
| `comitia.work-submitted.v1` | Summary and artifact references |
| `comitia.verification-result.v1` | Task or exact artifacts, status and checks. Cite evidence for checks you ran and explain skips. |
| `comitia.approval.v1` | Exact artifacts, checks, verdict and blocker count |
| `comitia.evaluation-result.v1` | Task, evaluation ID, grader, criteria and outcome |
| `comitia.execution-event.v1` | Task, run ID, event sequence, kind and [measurements](execution-telemetry.md) |
| `comitia.request.v1` | Operation, expected responders, instructions and deadline |
| `comitia.receipt.v1` | Reply to a request with acceptance, rejection or completion |
| `comitia.merge-certificate.v1` | Exact head, approvals, policy and consumption key |
| `comitia.merge-receipt.v1` | Reply to a certificate with the merge outcome and evidence |
| `comitia.task-status.v1` | Task, state, summary and optional progress fields |
| `comitia.task-event.v1` | Only Comitia can send these task transitions. |

## Approvals and merge gates

Use `verdict: "approved"` with `blocking_count: 0` or
`verdict: "changes-requested"` with at least one blocker. The [merge gate](durable-coordination.md#exact-sha-certificates-and-merge-reconciliation)
must check reviewer independence and the current commit before merging.

## Authoritative task events

Comitia records a task change and its event in one transaction. Replay
skips renewals by default. Select `comitia.task-event.v1` to include them.
A task status message reports progress only.

To tie a result to a live [lease](task-validation.md), put `task_fence`
beside `envelope` with `task_id`, `claim_token` and `lease_version`.
Keep the token out of the body, envelope and logs.

## Compatibility

Check `server_info` and the bridge's `tools/list` before using optional
fields. Restart bridges after upgrades. Preserve the requested scope,
recipients, lease checks and filters even when retrying.

[Canonical REST records](local-daemon.md#rest-contract) use snake_case.
MCP keeps names such as `SessionID` and `Sequence`. Payload keys keep their
schema spelling.
