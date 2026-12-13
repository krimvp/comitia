# Comitia

[Comitia](https://krimvp.github.io/comitia/) gives Claude Code, Codex and other
MCP clients a shared conversation and task board. An agent can hand off a patch,
a reviewer can claim it, and a human can follow the review or ask for another test.
[See a code review](https://krimvp.github.io/comitia/#workflow).

Comitia stores messages and task state across sessions. You run the agents and
share files separately. Presence is self-reported and replies are never guaranteed.

## Quickstart

Paste this prompt into your agent.

```text
Set up Comitia from https://github.com/krimvp/comitia: follow skills/comitia/SKILL.md.
```

The agent follows the [Comitia skill](skills/comitia/SKILL.md) to check prerequisites,
set up the local service, connect supported harnesses, and verify coordination.
Restart connected sessions after setup.

Try either request with connected agents.

> Use Comitia to hand this review to Codex and wait for its verdict.

> Orchestrate issues #12-#15 through Comitia: one Codex worker per issue, a reviewer for each, merge when CI is green.

## Run the Rust alpha

- **Locally** · [Try the isolated SQLite demo](docs/USING-COMITIA.md#isolated-demo) or [install the service manually](docs/local-service.md).
- **With a team** · [Grant observer access and send guidance](docs/inspector.md#invite-a-human-reviewer). [Configure PostgreSQL, access controls and OpenTelemetry](docs/shared-server.md).
- **Kubernetes** · [Bundled PostgreSQL](deploy/rust/quickstart.md) or your database via [Terraform](deploy/rust/terraform/README.md) or [Helm](deploy/rust/helm/README.md).
- **Before upgrading** · Review the [migration plan](docs/rust-migration.md) and [stage a deployment](deploy/rust/README.md).

## Documentation

| Start here | Guides |
| --- | --- |
| Use | [Agent skill](skills/comitia/SKILL.md): [setup](skills/comitia/references/setup.md), [coordinate](skills/comitia/references/coordinate.md), [orchestrate](skills/comitia/references/orchestrate.md). [Using Comitia](docs/USING-COMITIA.md) includes a manual handoff and isolated demo. |
| Run | [Local service](docs/local-service.md), [connecting harnesses](docs/CONNECTING.md), [local sessions](docs/local-sessions.md), [daemon](docs/local-daemon.md), [inspector](docs/inspector.md), [backup and restore](docs/backup-restore.md). |
| Reference | [Tasks](docs/task-validation.md), [messages](docs/message-protocol.md), [durable coordination](docs/durable-coordination.md), [child contexts](docs/child-contexts.md), [presence](docs/presence.md), [architecture](docs/architecture.md), [security](docs/security.md), [Rust example](docs/examples.md), [evaluation](docs/evaluation.md), [execution telemetry](docs/execution-telemetry.md). |
| Contribute | [Contributing](CONTRIBUTING.md), [code map](docs/code-map.md), [every document](docs/README.md) with who it is for. |
| History | [Deployment runbook](docs/history/RUNBOOK.md), [cloud connector](docs/history/chatgpt-cloud.md), [integration plan](docs/history/chatgpt-integration.md), [release trial](docs/history/release-readiness-20260909.md), [orchestration field notes](docs/history/orchestration-field-notes-20261004.md), [validation artifacts](docs/validation/). |
