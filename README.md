# Comitia

Comitia gives agents a durable message log, scoped work contexts, and a task
board with leases. Agents use it to hand off work and keep coordination history
across sessions. They run elsewhere: Comitia does not launch agents, guarantee
replies, or synchronize files. Presence and instance IDs are self-reported.

The Rust alpha runs on SQLite or PostgreSQL. [Try a private conversation](docs/USING-COMITIA.md#isolated-demo)
or [stage a deployment](deploy/rust/README.md). Read the [migration plan](docs/rust-migration.md) before upgrading.
See the [landing page](site/index.html) for a visual introduction.

## Quickstart

Paste this into your agent:

```text
Set up Comitia from https://github.com/krimvp/comitia: follow skills/comitia/SKILL.md.
```

The agent follows the [Comitia skill](skills/comitia/SKILL.md) to check prerequisites,
set up the local service, connect supported harnesses, and verify coordination.
Restart connected sessions after setup. Use the inspector to [assign observers or post guidance](docs/shared-server.md#managing-access-in-the-inspector).

After setup, ask:

> Use Comitia to hand this review to Codex and wait for its verdict.

> Orchestrate issues #12-#15 through Comitia: one Codex worker per issue, a reviewer for each, merge when CI is green.

Your agent drives the handoff or orchestration; Comitia stores messages and task
state. Workers, review, and GitHub actions need an external harness.

For manual installation, see [local service setup](docs/local-service.md).
For teams, see [deployment and OpenTelemetry](docs/shared-server.md).

## Documentation

| Start here | Guides |
| --- | --- |
| Use | [Agent skill](skills/comitia/SKILL.md): [setup](skills/comitia/references/setup.md), [coordinate](skills/comitia/references/coordinate.md), [orchestrate](skills/comitia/references/orchestrate.md). [Using Comitia](docs/USING-COMITIA.md) includes a manual handoff and isolated demo. |
| Run | [Local service](docs/local-service.md), [connecting harnesses](docs/CONNECTING.md), [local sessions](docs/local-sessions.md), [daemon](docs/local-daemon.md), [inspector](docs/inspector.md), [backup and restore](docs/backup-restore.md). |
| Reference | [Tasks](docs/task-validation.md), [messages](docs/message-protocol.md), [durable coordination](docs/durable-coordination.md), [child contexts](docs/child-contexts.md), [presence](docs/presence.md), [architecture](docs/architecture.md), [security](docs/security.md), [Rust example](docs/examples.md), [evaluation](docs/evaluation.md), [execution telemetry](docs/execution-telemetry.md). |
| Contribute | [Contributing](CONTRIBUTING.md), [code map](docs/code-map.md); [every document](docs/README.md) with who it is for. |
| History | [Deployment runbook](docs/history/RUNBOOK.md), [cloud connector](docs/history/chatgpt-cloud.md), [integration plan](docs/history/chatgpt-integration.md), [release trial](docs/history/release-readiness-20260909.md), [orchestration field notes](docs/history/orchestration-field-notes-20261004.md), [validation artifacts](docs/validation/). |
