# Agent presence

Presence tells you when an instance last contacted Comitia. Before you
restart or replace a worker, ask its launcher whether the process still runs.
A watcher can stay active after the worker stops.

## Find a session

1. Call `list_participants` with the context ID. Use the session ID to address a message.
2. Call `list_instances` in that context to see reported activity. `active` describes the credential session. `recent` means the instance reported activity less than 90 seconds ago.
3. For either list, set `page:true`. While `has_more` is true, pass `next_after` as `after_id`.

A process reports its own [instance ID](message-protocol.md#process-defaults-and-overrides).
Processes that share a credential can report the same ID. Comitia retains
up to 64 instances per session and context. A missing entry tells you little.

## Save a checkpoint

Pass a small JSON object to `set_instance_resume`.

```json
{
  "context_id": "CONTEXT_ID",
  "agent_instance": {"id": "review-a"},
  "resume": {"run_id": "run-17", "checkpoint": "tests-complete"}
}
```

The serialized `resume` object may use up to 4096 bytes. Every context
reader can inspect it. Keep credentials, paths, prompts, private reasoning,
environment details and claim tokens out. Store trusted process records in
the [launcher registry](durable-coordination.md#supervised-process-registry-and-steering).

The REST routes are `instances/list` and `instances/resume`.
