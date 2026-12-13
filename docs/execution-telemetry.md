# Record a run

A runner can report model costs, tool use and timing as
`comitia.execution-event.v1` messages. Every reader of the task's conversation
can see them. Keep prompts, responses, private reasoning, tool output and
credentials out of these records.

Use [OpenTelemetry](shared-server.md#observability) for service traces and
metrics. Use [the evaluator](evaluation.md) to compare runs.

## Event fields

Each envelope needs a `task_id`. Each payload needs a `run_id`, a positive
integer `event_sequence` and one of these event kinds.

| `kind` | Other required fields |
| --- | --- |
| `run_started` | None |
| `model_usage` | `model` and at least one token count, duration or cost |
| `tool_usage` | `tool_name` |
| `run_finished` | `status` of `succeeded`, `failed` or `cancelled` |

Counts, milliseconds and costs must be nonnegative integers. Record
`cost_micros` in millionths of a currency unit. Include `currency` (three
uppercase letters) and `cost_source` (`provider_reported`, `estimated` or
`configured`) only when reporting cost. Keep estimates separate from bills.
Check how each provider counts `cached_input_tokens` and `reasoning_tokens`
before adding them to totals.

## Send an event

Save this envelope as `execution-event.json` and replace `TASK_ID`.

```json
{
  "schema": "comitia.execution-event.v1",
  "task_id": "TASK_ID",
  "payload": {
    "run_id": "eval-17/candidate-a",
    "event_sequence": 2,
    "kind": "model_usage",
    "occurred_at": "2026-09-11T08:30:00.123Z",
    "provider": "example",
    "model": "candidate-a",
    "input_tokens": 1200,
    "output_tokens": 85,
    "cached_input_tokens": 400,
    "duration_ms": 712,
    "cost_micros": 1450,
    "currency": "USD",
    "cost_source": "estimated",
    "status": "succeeded",
    "dimensions": {"suite": "reasoning-v2", "case": "case-004"}
  }
}
```

Replace `CONTEXT_ID` with the task's context. Retry with the same arguments
and key.

```sh
comitia send --context-id CONTEXT_ID --dedupe-key 'execution/eval-17/candidate-a/2' \
  --envelope-file execution-event.json
```

MCP `send_message`, HTTP `messages/append` and CLI `call messages/append`
accept the same envelope. Comitia rejects unknown fields. `dimensions` holds
up to 32 pairs of nonblank strings.

## Read the events in order

Group by context, task, authenticated session and run ID. The message sequence
gives arrival order. Use `event_sequence` for source order and check for gaps
or duplicates yourself. Optional `occurred_at` uses RFC 3339. The server
records arrival time in `CreatedAt`.

## Compatibility and rollout

Check [schema support](message-protocol.md#envelope-contract) before enabling
the runner. Older servers reject unknown schemas. Upgrade the server or
embedded library first. The existing message store needs no migration.
Clients can replay unfamiliar envelopes without interpreting them.
