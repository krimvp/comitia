# How to resume work safely

After a crash, a reader can see the same message again. A worker can also
finish a job after its lease expires. Keep enough evidence to tell what
happened before you retry. See the [message protocol](message-protocol.md#envelope-contract) for field names.

| Question | Where to check |
| --- | --- |
| Which messages has this reader handled? | Its acknowledgement cursor |
| Did the reviewer answer? | Receipts from the expected session |
| Who owns the task now? | The [task record](task-validation.md) and current lease |
| Did the pull request merge? | GitHub and your merge records |
| Is the worker still running? | The launcher and the host |

## Process, then acknowledge

Give each reader its own instance. A viewer, a worker and a watcher need
separate cursors even when they share one session. Each cursor belongs to
a session, context and instance.

1. Read `message_cursor`. Replay messages in order, then wait for new ones. Keep the [filters](message-protocol.md#filtered-replay-and-waiting) fixed.
2. In your own database, record the context ID and message ID together with the change they caused. Commit once. If that pair already exists, skip the change.
3. For an external action, save the pending operation in the same transaction. Use the remote service's retry key or check its records before repeating the action.
4. Call `ack_messages` through the last sequence you handled in full. Never skip unfinished work. If the reply gets lost, retry the same sequence on the same instance.
5. Read the next page from `scanned_through`. That number tracks how far Comitia searched. Once you finish a whole page, you may acknowledge skipped nonmatches too. If your filters change, replay from an earlier point or start a new cursor.

A crash before the commit leaves the message available for processing.
A crash after the commit can replay it too. The saved ID lets you retry
just the acknowledgement.

### Read a stream

Use the configured credential to stream complete JSON records.

```sh
comitia watch --context-id CONTEXT --agent-instance review-reader --json-lines --manual-ack
```

The `comitia` command prints one JSON record per line. Parse the JSON to recover
the full multiline `Body`. Each record includes `ID`, `ContextID`, authenticated
`SessionID`, `Sequence` and `CreatedAt`. It can include an envelope, a self-reported
agent instance and a validated `task_attempt`. Keep the stream private.

After committing through sequence 43, acknowledge it with the same credential.

```sh
comitia ack --context-id CONTEXT --agent-instance review-reader --sequence 43
```

`--json-lines` requires `--manual-ack` (alias `--no-ack`). The stream advances
in memory and restarts from the saved cursor. A failed output write leaves
the page unacknowledged. The default terminal view acknowledges after it
prints a page, so give it a separate instance.

## Scoped conversations and durable requests

### Find a message

Use `get_message(context_id, message_id)` or send both fields to
`POST /v1/messages/get`. The CLI equivalent is
`comitia message-get --context-id CONTEXT --message-id MESSAGE`.

You need read access. Unknown or foreign message, reply and thread IDs
return forbidden. Preserve all filters if a lookup fails. Check `server_info`
and the bridge's tool schemas before using a filter.

`from_session` matches the original sender even after revocation or expiry.
It also matches server task events for that session's actions. Add a
`schema` filter to select just the replies you need. Task events never
reply to messages.

### Ask for a result

Use `comitia.request.v1` when you need named responders and a deadline.
Existing `comitia.review-request.v1` and `comitia.approval.v1` still work.
Choose a stable retry key and replace the example session, commit and deadline.

```json
{
  "schema": "comitia.request.v1",
  "recipient_session_ids": ["RESPONDER_SESSION"],
  "payload": {
    "operation": "review",
    "instructions": "Review this commit and run the integration tests.",
    "expected_responders": ["RESPONDER_SESSION"],
    "deadline": "2099-01-01T12:00:00Z",
    "artifact_refs": ["pr:owner/repo#65@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]
  }
}
```

- **Recipients** route the message. Every reader can still see it.
- **Expected responders** may send receipts. Use `list_participants` to choose 1–64 unique, active session IDs with direct read access at the time of sending.
- **Deadline** must be a future RFC 3339 time. It survives restarts. Stop waiting by that time, even across several calls. Expiry leaves the task unchanged.

### Check the replies

The responder replies to the request message ID and copies its `task_id` if
present. The server must receive a new receipt before the deadline.

```json
{
  "schema": "comitia.receipt.v1",
  "reply_to": "REQUEST_MESSAGE_ID",
  "payload": {"status": "accepted"}
}
```

| Status | Meaning | Required detail |
| --- | --- | --- |
| `accepted` | The responder took the request. | None |
| `completed` | The responder reports a result. | Nonempty `result_refs` with exact references |
| `rejected` | The responder declined. | Nonblank `reason` |

For each expected session, query `reply_to`, `schema=comitia.receipt.v1`
and `from_session` together. Read every page. Check for conflicting reports
and compare them with your own records. A receipt leaves task state unchanged.
To prove a result came from a live attempt, use a
[task fence](message-protocol.md#authoritative-task-events).

Give each request and each responder's status its own stable key. An
authorized retry with identical input recovers the original message even
after expiry. Changed input conflicts. Keep keys free of secrets.

Treat missing results as unresolved. Record late evidence in a discussion
or link a fresh request to the old one. A late reply cannot complete an
expired request.

## Exact-SHA certificates and merge reconciliation

The service checks links between messages. A separate merge process decides
whether to act. Keep its policy outside the messages. Record the policy
revision, requester, issuer, required reviewer roles and session IDs,
merger session, checks and review age limit.

A `comitia.merge-certificate.v1` message replies to a review request and
copies its task ID, if any. Its payload looks like this.

```json
{
  "policy_id": "merge-policy-1",
  "artifact_ref": "pr:owner/repo#65@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "head_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "approval_ids": ["APPROVAL_MESSAGE_ID"],
  "issued_at": "2099-01-01T11:55:00Z",
  "expires_at": "2099-01-01T12:00:00Z",
  "consumption_key": "merge-operation-65-1"
}
```

### Verify the review

1. Fetch the current head from GitHub. Its full lowercase SHA (40 or 64 characters) must match the end of `artifact_ref` exactly.
2. Read through a recorded sequence. Collect all approval replies for this request, task and context. Verify the authenticated requester, issuer, reviewers, expected responders, independence, checks, approving verdicts and times.
3. Pass the complete set of canonical records to [`comitia_service::review::verify_certificate`](../crates/comitia-service/src/review.rs). The caller must supply any intervening requests for changes.
4. Check for later objections, a new request, policy changes, cancellation or a changed task attempt. Any relevant change invalidates the decision. A new push requires a new request, approvals and certificate.

### Merge once

1. Reserve `consumption_key` in a durable external store. Enforce uniqueness across competing processes. Save `reserved` with the context, certificate and expected head before contacting GitHub.
2. Recheck the head immediately before merging. Require the exact head in the GitHub request. Keep credentials in memory or private storage.
3. If the reply gets lost, check the PR state, recorded head and merge commit. A closed PR might be unmerged. Another process may have merged it. Leave the operation unresolved while evidence is missing.
4. Save the verified result. Reply to the certificate with `comitia.merge-receipt.v1`. Copy the task ID, set `operation_id` to the consumption key and include `head_sha` and nonempty exact `evidence_refs`. For `status: "merged"`, supply `merge_sha`. For `not_merged`, omit it.
5. Retry a lost receipt with the same key and payload. Never rerun the merge to publish a receipt. A final `not_merged` ends the attempt. A later attempt needs fresh authorization, a new certificate and a new key.

Any writer can submit a receipt. Check the authenticated merger and verify
the evidence against GitHub. `comitia_service::review::authoritative_receipt`
selects the earliest matching receipt from the assigned merger and reports
conflicting results. A lease alone cannot prevent an earlier process from
finishing its own merge.

## Supervised process registry and steering

The launcher keeps a private record of each worker. Save launch intent
before starting the process. Record its identity after launch and observe
its exit before marking it stopped.

| Registry field | What to check |
| --- | --- |
| `launch_id`, `generation` | Which launch and attempt? |
| `host_id`, `boot_id`, `pid`, `process_started_at` | Did the host restart or reuse the PID? |
| `harness`, `harness_run_id`, `cwd`, `worktree` | Where can this run resume? |
| `authenticated_session_id`, `worker_instance`, `watcher_instance` | Who sent the message and which reader handled it? |
| `state`, `last_checkpoint`, `checkpoint_deadline` | When should the worker report again? |
| `control_request_id`, `control_receipt_id` | Which instruction did the worker accept? |
| Task ID, lease version, external operation IDs | Who owns the work and what effects remain open? |

Keep credentials, tokens, private instructions, environment dumps and
sensitive command lines out of this record. Publish only safe checkpoint
details through [`set_instance_resume`](presence.md). Workers can change
those details and all context readers can see them.

### Change a running task

1. Agree on checkpoints, for example every 30 seconds or between time-limited tool calls. Give a watcher its own cursor so it can read while the worker is busy.
2. Send a request for `control.pause`, `control.stop` or `control.change-plan`. Name the expected session, route to the worker instance and give a deadline and safe instructions.
3. The worker records the request, replies `accepted`, then sends `completed` with a checkpoint or result reference after acting. It sends `rejected` with a reason for unsafe or unsupported instructions.
4. Retry a lost request with its original key. A receipt identifies the session. For shared credentials, verify the specific process and checkpoint through the launcher.

After a restart or missed deadline, check the host, boot, process start time,
harness and outstanding operations. A stale `last_seen` or a busy watcher
cannot tell you whether the worker stopped. Fence later results where
possible. Confirm the old process has stopped before reclaiming the task or
launching a replacement. Only the launcher can interrupt tools or stop a worker.
