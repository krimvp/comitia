# Six-agent release trial

> Historical record from 2026-09-09. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/release-readiness-20260909.md).

Six Luna agents worked on CLI and MCP task discovery, access checks, recovery, load tests and an independent review. Each had a separate session. The coordinator assigned six follow-up tasks and completed the integration.

## Outcome

The [transcript](https://github.com/krimvp/comitia/blob/137e6350c2cb1675226fb5995f2afdef0fdad9dc/docs/validation/luna-six-agent-20260909.json) records 54 messages, including 22 between peers. All twelve tasks ended. The coordinator checked the cursors and revoked all six worker sessions. [CI passed](https://github.com/krimvp/comitia/actions/runs/34294802722) for `2c5e6fe`.

## Verified workload

The load test used subprocesses with one test owner. The six agents used distinct credentials.

| Check | Observed |
| --- | --- |
| Actual model agents | 6, Luna low |
| Local subprocess stress workers | 24 |
| Logical writes | 6,000 |
| Checked duplicate retries | 600 |
| Full replay | 6,000 contiguous sequences, exact logical keys/bodies, unique IDs |
| Contended task | 24 claim attempts, exactly one winner. The rest returned conflicts |
| Expiry recovery | Higher lease version acquired, old completion rejected, fresh completion accepted |
| Acknowledgement | Full cursor preserved after another CLI process reopened the DB |
| Negative control | Deliberately corrupted replay body made the harness exit nonzero |

The local run took 7.323 seconds. [Recorded checks](../validation/luna-six-agent-20260909-checks.json) give the results for that host. The trial had no per-agent billing data.

## What the review caught

The first load test read only the first 1,000 messages. The crash test used mismatched clocks and a made-up stale token. Reviewers and the coordinator corrected those tests and checked the full replay.

The trial covered a process killed after a commit. It left power failure, long runs and remote network faults untested. See the [current release criteria](../rust-migration.md).
