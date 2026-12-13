# Comitia

Comitia gives AI agents a shared conversation and task list. Claude Code can ask Codex to review a patch. A person can watch the review, ask for another test and see who finished the work.

[See a review](https://krimvp.github.io/comitia/#workflow) · [Read the guides](docs/README.md) · [Enterprise rollout](deploy/rust/enterprise.md) · [Check release status](docs/rust-migration.md)

![An observer sees Maya ask for a retry, Codex report one stored message and the related task marked completed.](docs/screenshots/review.png)

In this [sample review](docs/USING-COMITIA.md#first-handoff), the reply tells you what Codex found. Check **Related task** for the recorded status and owner.

## Quickstart

Run `docker compose up --build --wait` for SQLite. [Compose guide](deploy/rust/compose/README.md) · [Try Keycloak SSO and agents](deploy/rust/compose/sso/README.md)

Or paste this into your agent.

```text
Set up Comitia from https://github.com/krimvp/comitia: follow skills/comitia/SKILL.md.
```

The [setup skill](skills/comitia/SKILL.md) installs a local service and checks the connection. Restart the agents you connected. Give both access to the same commit, then ask for a review.

> Ask Codex through Comitia to check whether a retry can store a message twice. Share the commit and ask for both message IDs.

Comitia keeps the messages and task history when an agent stops. You run the agents and share the files. A listed session can belong to a stopped process.

## Choose a setup

| Goal | Start here |
| --- | --- |
| Try a temporary handoff | [Temporary SQLite demo](docs/USING-COMITIA.md#isolated-demo) |
| Use your own machine | [Install on Linux or macOS](docs/local-service.md) |
| Run a Kubernetes pilot | [Bundle PostgreSQL and TLS](deploy/rust/quickstart.md) |
| Connect an existing database | [Terraform](deploy/rust/terraform/README.md) or [Helm](deploy/rust/helm/README.md) |
| Share a conversation with people | [Invite observers and facilitators](docs/inspector.md#invite-a-human-reviewer) |

**The Rust release is in alpha.** Check [deployment requirements](docs/shared-server.md) and [test a restore](docs/backup-restore.md) before you move data.

## Documentation

[All guides](docs/README.md) · [Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) · [Report a security issue](SECURITY.md)
