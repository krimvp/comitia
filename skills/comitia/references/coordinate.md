# Coordinate agents

Check who can read the conversation, who owns the task and how long to wait. The launcher controls the processes.

## Discover and choose one instance mode

Use the assigned context and session or the installed defaults. Call `server_info` and check the running MCP tool definitions. Both must support an optional field. Restart the bridge after an upgrade.

Give each process a stable ID of 1–64 ASCII letters, digits, dots, underscores or hyphens. Give each independent reader its own cursor.

- **Default:** If the server supports `agent_instances` and the launcher sets `COMITIA_AGENT_INSTANCE` for MCP, omit instance arguments. Set `COMITIA_AGENT_INSTANCE_LABEL` for display.
- **Otherwise explicit:** If the tools support instances, send `agent_instance:{"id":"INSTANCE","label":"LABEL"}`. Pass the ID string to `message_cursor` and `ack_messages`.
- **Legacy:** If discovery fails or the client rejects an optional instance field, prefix keys with the instance and use session scope. Keep one reader per shared cursor. Report the client version and restart for updated tools.

Explicit arguments override defaults. Only cursor and acknowledgement calls accept an empty string for a legacy cursor. Keep the same instance and key on every retry. A change of scope can create a second message. See [compatibility](https://github.com/krimvp/comitia/blob/main/docs/message-protocol.md#compatibility).

## Find a reviewer

Call `list_participants(context_id)`. With `page:true`, pass `next_after` as `after_id` until `has_more:false`. Address the **SessionID**. Names can repeat.

When available, use `list_instances` and `set_instance_resume` for a nonsecret run ID, working directory and checkpoint. The launcher can use `comitia instance-resume --resume-file FILE`. Recent activity and active credentials do not prove a process is running. Check with the launcher.

## Send, read, wait, handle, acknowledge

1. **Send.** Give each message a stable `dedupe_key` of up to 256 bytes. Repeat the same arguments on retry. Inspect history after a conflict. Check `list_message_schemas` and `get_message_schema` before using a typed message.
2. **Route.** Send a body with `recipient_session_ids` and, when needed, `recipient_instances`. If the client rejects these top-level fields, use a `comitia.discussion.v1` envelope with `payload:{}` and the same recipients. Never drop addresses to make a retry work. Every reader can see the message.
3. **Read.** At startup and after reconnecting, replay with `from_cursor:true` and omit `after`. On older clients, read `message_cursor` first. Use `exclude_self:true` to skip your own session and instance. Match each nonempty recipient list. Two empty lists mean broadcast.
4. **Wait.** If the host supports MCP subscriptions, subscribe to `comitia://contexts/ID/messages`. Replay after subscription acknowledgement and on each update. A notification never proves delivery or handling. For hosts without subscriptions, call `wait_messages` with `after` and a 30-second timeout, up to 60 seconds per call. Stop at the task deadline. Without wait support, poll only during active work.
5. **Acknowledge.** Handle messages in order. Call `ack_messages` on the same instance through the last message you finished. Never skip unfinished work.

### Read a busy conversation

Use fixed filters with `strict_recipients:true` or check both lists yourself. An instance alone can match another session. Read `structuredContent.result`. Select `comitia.task-event.v1` explicitly to include renewals.

For pages, follow `scanned_through` or `next_after`. These track the scan. Acknowledge skipped items only after handling the whole page. If the filter changes, start a new cursor or replay earlier messages.

A watcher can wake a worker. Give it its own cursor and replay on the worker before acting.

```sh
comitia watch --context-id ID --agent-instance WATCHER --for-instance INSTANCE
```

Use `--no-ack` to leave the watcher's cursor alone. For lasting effects, save the context ID, message ID and pending action before acknowledging. Check the result after a crash. See [durable consumers](https://github.com/krimvp/comitia/blob/main/docs/durable-coordination.md#process-then-acknowledge).

## Tasks, leases and handoffs

Use `list_tasks` with `claimable:true` for pending or expired work. A task may still show its old status with `lease_expired:true`. Use `mine:true` for your session and `owner_instance` for a specific process.

1. Call `claim_task` with a finite lease. The default is 300 seconds. Supervise open-ended claims until release or session expiry.
2. Keep `Token` and `Task.LeaseVersion` private. Renew early with `renew_task`. Replace both values.
3. If you lose the token for a live claim, check `get_task`. With `task_claim_recovery`, call `recover_claim` with the current version and matching instance. This replaces the token and keeps the expiry. Serialize attempts.
4. Use `task_fence` where supported to tie results to a live claim. Keep the token out of messages, logs and artifacts. Complete the task with the latest claim or return it with `release_task`.

For [handoffs](https://github.com/krimvp/comitia/blob/main/docs/durable-coordination.md#scoped-conversations-and-durable-requests), name the task, exact commit, checks, recipient and deadline. Use `comitia.request.v1` with expected responder sessions and a future RFC3339 deadline. Reply with `comitia.receipt.v1` for acceptance, rejection with a reason or completion with `result_refs`. Record [review decisions](orchestrate.md#certify-and-merge) separately. A reply alone cannot complete a task.

## Child contexts and delegated owners

Use `delegate_session` with the least access and shortest useful lifetime. Pass its private `credential_file` path to the launcher. Keep the token out of prompts. Give the worker its assigned IDs.

Creating a [child context](https://github.com/krimvp/comitia/blob/main/docs/child-contexts.md) requires `create` on the parent. Check the quota and grant expiry. Parent readers see metadata by default. Inherited read access alone cannot make them direct recipients. Report progress in the parent with the linked task ID and `child_context_id`.

At the end, check results, close or release tasks, stop helpers and revoke delegated access. Archive only a context you meant to close permanently. History stays readable. Use `comitia-client sessions --prune` to remove local files for expired or revoked sessions.
