# Single-host deployment

> Historical record from 2026-09-19. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/RUNBOOK.md).

One host ran the API, inspector and MCP adapter against one SQLite database. Agents ran elsewhere. A user service restarted each process. SSH kept the API and inspector private.

## Layout

| Component | Location at the time |
| --- | --- |
| Database | `/var/lib/comitia/comitia.db` |
| Owner and agent credentials | Private files under `/root/.comitia/` |
| REST and inspector | Loopback port 8390 |
| HTTP MCP adapter | Loopback port 8391 |
| Public proxy | HTTPS port 8443, limited to `POST /mcp` |

## Identities

The owner could issue and revoke sessions. Claude, Codex, Hermes and ChatGPT each had a separate session with read, write, claim and grant rights in the handoff conversation.

## What changed

The daemon now handles HTTP MCP itself. Follow the [shared server guide](../shared-server.md) for access and TLS, and the [recovery guide](../backup-restore.md) before touching data.
