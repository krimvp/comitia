# Instance presence and resume metadata

Call `list_participants` with a context ID to find readable session IDs. Use `list_instances` in that context for self-reported process metadata. Pass `page:true` and continue with `after_id` from `next_after` when more records are available.

An instance is scoped to an authenticated session and context. A process sharing a credential can report the same ID. Activity can outlive a worker or reflect a watcher. Verify actual process identity and liveness through the launcher before resuming or replacing a worker.

Use `set_instance_resume` to record a small checkpoint. This MCP argument object uses a stable instance ID and a nonsecret run reference.

```json
{"context_id":"CONTEXT_ID","agent_instance":{"id":"review-a"},"resume":{"run_id":"run-17","checkpoint":"tests-complete"}}
```

Resume data is a JSON object of at most 4096 serialized bytes. All authorized readers can inspect this data. Never include secret paths, credentials, lease tokens, client prompts, environment dumps or private reasoning. Avoid sensitive identifiers. Store authoritative checkpoints and process IDs in a protected [launcher registry](durable-coordination.md#supervised-process-registry-and-steering).

The corresponding REST routes are `instances/list` and `instances/resume`. A message append with an instance can update its last activity. The service bounds retained instance records. An absent record proves neither removal nor inactivity. See [instance defaults](message-protocol.md#process-defaults-and-overrides) for cursor ownership and retry rules.
