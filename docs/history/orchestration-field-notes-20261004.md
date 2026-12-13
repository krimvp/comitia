# Running six local processes

> Historical record from 2026-10-04. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/orchestration-field-notes-20261004.md).

A Claude Code session coordinated up to six processes on one Linux machine under WSL2. Codex workers implemented changes. Other agents reviewed them and handled merges.

## The setup that worked

Each worker had a worktree, a durable scratch directory and a distinct instance ID. Reviewers checked a specific commit. The coordinator kept a record of what still needed review.

The team lost time watching logs for messages, filtering replies by hand and checking whether idle agents were still running. A shared credential also made ownership hard to trace. These observations led to the changes below.

| Gap | Issue | Shipped in |
| --- | --- | --- |
| 1-2. Waiting and filtered replay | [#13](https://github.com/krimvp/comitia/issues/13) | [#26](https://github.com/krimvp/comitia/pull/26), [#40](https://github.com/krimvp/comitia/pull/40) |
| 3. Presence and resume metadata | [#14](https://github.com/krimvp/comitia/issues/14) | [#30](https://github.com/krimvp/comitia/pull/30) |
| 4. Default instance from the environment | [#15](https://github.com/krimvp/comitia/issues/15) | [#27](https://github.com/krimvp/comitia/pull/27) |
| 5, 10. Field-level errors and `server_info` | [#16](https://github.com/krimvp/comitia/issues/16) | [#39](https://github.com/krimvp/comitia/pull/39) |
| 6-7. Typed approvals, instance-owned tasks | [#18](https://github.com/krimvp/comitia/issues/18) | [#24](https://github.com/krimvp/comitia/pull/24) |
| 8, 8a, 9, 11. Any harness, Linux installer | [#17](https://github.com/krimvp/comitia/issues/17) | [#21](https://github.com/krimvp/comitia/pull/21) |
| Delegated launch, task status | [#9](https://github.com/krimvp/comitia/issues/9), [#11](https://github.com/krimvp/comitia/issues/11) | [#36](https://github.com/krimvp/comitia/pull/36), [#25](https://github.com/krimvp/comitia/pull/25) |

## Lessons for the launcher

- Keep prompts and results outside temporary storage. A restart can erase them.
- Check the working directory when you resume an agent. The original run sometimes resumed in the wrong checkout.
- If a worker cannot write Git metadata, let it hand the file list and proposed commit message to the coordinator.
- Match every approval to a revision. A new commit needs a new review.

Use the [current team workflow](../../skills/comitia/references/orchestrate.md) for launch, review and recovery.
