# Tasks and leases

A task names a piece of work. A lease gives one session the right to finish it for a limited time.

Use `list_tasks` or `call tasks/list` with a context ID. Filter by `status`, `claimable`, `owner_session`, `owner_instance` or `mine`. For more pages, set `page:true` and pass `next_after` as `after_id` while `has_more` is true. Keep the filters fixed. Check `get_task` before acting.

## Complete lease loop

The [demo](../scripts/demo.sh) creates a task, claims it, renews the lease and completes it. Run it from the repository root with the [demo tools](USING-COMITIA.md#isolated-demo).

```sh
bash scripts/demo.sh
```

When you use MCP, read each result from `structuredContent.result`. Keep the latest token **and** version together. Pass tokens only in private tool arguments.

| Tool | Arguments | Returned value |
| --- | --- | --- |
| `create_task` | `{"context_id":"CONTEXT_ID","title":"First task","body":"Verify the lease loop"}` | Task with `ID` and `Status` |
| `claim_task` | `{"task_id":"TASK_ID","lease_seconds":300,"agent_instance":{"id":"demo-worker"}}` | `Task.LeaseVersion` and `Token` |
| `renew_task` | `{"task_id":"TASK_ID","claim_token":"CLAIM_TOKEN","lease_version":1,"lease_seconds":300}` | New token and incremented version |
| `complete_task` | `{"task_id":"TASK_ID","claim_token":"NEW_TOKEN","lease_version":2}` | Completed task |

## If a lease changes

- **Running out of time?** Renew early. A fixed lease lasts up to 86400 seconds. An open-ended lease ends with the session.
- **Lost the token?** For a live claim, call `recover_claim` with the task ID, current version and matching instance when needed. It replaces the token and keeps the expiry.
- **Stale claim?** Stop work that requires ownership. Another worker may take over after expiry or loss of access.

## Authoritative events and terminal outcomes

Check the task record and [server events](message-protocol.md#authoritative-task-events). The service writes both in one transaction. A message saying “done” leaves the task open.

| Action | Result |
| --- | --- |
| `release_task` | Another worker can claim the task. |
| `complete_task`, `fail_task`, `cancel_task` | The task ends. |

For create, claim, renew, fail and cancel, save a unique `operation_id` for the session before you send. If the reply is lost, retry the same request once at a time. A repeated claim or renewal can return a new token for the same lease version. Check any external effects before you repeat the work.
