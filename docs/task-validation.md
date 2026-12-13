# Task discovery and concurrency

Use `list_tasks` or `call tasks/list` with `context_id`. For paginated results use `page:true` and copy `next_after` to `after_id` while `has_more` is true. Keep the same filters. Filter on `status`, `claimable`, `owner_session`, `owner_instance` or `mine`. Inspect a known ID with `get_task`. Re-read before acting on stale results.

## Complete lease loop

Run in the same shell as [the isolated demo](USING-COMITIA.md#isolated-demo). The API expects the current claim token and lease version together. The example uses protected files and reads the secret through jq to keep it out of process arguments. Keep shell tracing disabled.

```sh
task_id=$(jq -nc --arg c "$context_id" '{context_id:$c,task:{title:"Review"}}' \
  | agent_call tasks/create | jq -er .task.id)
jq -nc --arg t "$task_id" '{task_id:$t,lease_seconds:300}' \
  | agent_call tasks/claim >"$demo/claim.json"
jq -ec '.claim | {task_id:.task.id,claim_token:.token,lease_version:.task.lease_version,lease_seconds:300}' \
  "$demo/claim.json" | agent_call tasks/renew >"$demo/renewed.json"
jq -ec '.claim | {task_id:.task.id,claim_token:.token,lease_version:.task.lease_version}' \
  "$demo/renewed.json" | agent_call tasks/complete >"$demo/completed.json"
jq -e '.task.status == "completed"' "$demo/completed.json"
```

An MCP worker can use the equivalent sequence below. Substitute the latest values from `structuredContent.result`. Provide tokens only through private tool arguments.

| Tool | Arguments | Returned value |
| --- | --- | --- |
| `create_task` | `{"context_id":"CONTEXT_ID","title":"First task","body":"Verify the lease loop"}` | Task with `ID` and `Status` |
| `claim_task` | `{"task_id":"TASK_ID","lease_seconds":300,"agent_instance":{"id":"demo-worker"}}` | `Task.LeaseVersion` and `Token` |
| `renew_task` | `{"task_id":"TASK_ID","claim_token":"CLAIM_TOKEN","lease_version":1,"lease_seconds":300}` | New token and incremented version |
| `complete_task` | `{"task_id":"TASK_ID","claim_token":"NEW_TOKEN","lease_version":2}` | Completed task |

Use finite leases, up to 86400 seconds, and renew early. An `open_ended` lease is bounded by the holder session. Expiry or loss of authority can make a leased task claimable again. Stop owner-only work on a stale claim. For a live lost claim, use `recover_claim` with the task ID, current version and matching instance when applicable. It rotates the token without extending the lease. Never publish claim tokens or put them in messages.

## Authoritative events and terminal outcomes

Task changes append [server-authored events](message-protocol.md#authoritative-task-events) in the same transaction. `complete_task`, `fail_task` and `cancel_task` lead to terminal states. `release_task` returns work to pending. A status message alone never completes work.

For create, claim, renew, fail and cancel, persist a unique session-scoped `operation_id` before sending. Retry identical arguments after a lost response. Changing the request can conflict. A successful claim or renew retry rotates the token while preserving the recorded current lease version. Serialize retries. Recovery of a response cannot make an external side effect idempotent.

Use [the conformance tests](../tests/conformance/run.py) for real transport and restart checks and [the evaluation guide](evaluation.md) to compare coordination strategies.
