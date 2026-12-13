# Run a team of agents

One coordinator plans the work. Workers make changes. Reviewers check a specific commit. A separate merge process acts only when the user's policy permits it.

Use [the coordination guide](coordinate.md) for tool calls. The launcher owns the processes. Comitia records who took a task and what happened.

## Roles

| Role | Responsibility | Limit |
| --- | --- | --- |
| Coordinator | Assign tasks, settle questions and record the review policy | Leave each worker's files to that worker. |
| Worker | Make and test one change in its own worktree | Stay within the assigned files. |
| Reviewer | Check the exact revision and report findings | Leave the code unchanged. |
| Merge agent | Check the current head and the user's merge rules | Never merge an unapproved revision. |

Set a limit on concurrent workers. Match effort to risk. Give reviewers enough time to repeat the checks.

## Identity and messages

Give each task owner a separate session with the least access it needs. Pass its private credential path to the launcher. Keep tokens out of prompts and logs.

Give each process a stable instance ID. Use the launcher to set `COMITIA_AGENT_INSTANCE` for MCP or follow [the other modes](coordinate.md#discover-and-choose-one-instance-mode). Address both the session and the instance when they matter.

Record the process identity, run ID, worktree and last checkpoint outside the conversation. After launch or resume, publish only the details other readers can see safely. Keep the JSON object within 4096 bytes.

```sh
comitia-client --credential-file PATH instance-resume --context-id RUN_CONTEXT \
  --agent-instance codex-repo-issue-10 --resume-file resume.json
```

Workers attach the task ID to each report.

- Use `comitia.task-status.v1` for a plan, progress, blockers or the final handoff. State what changed and where to find the result.
- Use `comitia.verification-result.v1` for each check. Include evidence for a pass or failure. Give a reason for `not_run`.
- Use `comitia.request.v1` when you need a reply. Name the expected sessions and set an absolute deadline. An unanswered request remains open.

Keep full reports in the worktree or a private shared location. Send only the summary and path. Handle each message before acknowledging it. A watcher needs a separate cursor.

## Workspace layout

| Location | Purpose |
| --- | --- |
| Main checkout | Keep the starting revision clean. |
| One worktree per task | Give each worker a separate branch. |
| One detached worktree per review | Check the precise commit under review. |
| Durable run directory | Store prompts, results, logs and process records across restarts. |

## The loop

1. **Plan.** Identify dependencies, assign files and define how to judge the result. Record the trusted reviewer sessions, policy version, issuer, merger and required checks outside the messages.
2. **Open a conversation.** Create a run task in the parent and link it to a child with `create_context`. The parent grant needs `create` and must outlast the run. Post the child ID and task status to the parent.
3. **Launch.** Record the launch plan first. Give each worker the assignment, IDs, worktree, tests and deadline. Save the actual process and harness IDs. Workers claim tasks with finite leases and renew them early.
4. **Steer.** Answer questions while independent work continues. For a change of direction, ask for a receipt and evidence at the next checkpoint. Check what the worker did before assuming the change took effect.
5. **Hand off.** A worker can commit when authorized. If it cannot write Git metadata, it supplies the file list and commit message. Review the diff and run checks before pushing within the user's authority.
6. **Review.** Start a fresh reviewer on the exact head. Send a review request with the assigned sessions, deadline and `pr:owner/repo#N@FULL_SHA`. The reviewer repeats the checks and replies with `comitia.approval.v1`, the exact artifact, verdict, checks and blocking count.
7. **Resolve findings.** Record each issue once with `comitia.finding.v1`, file, line and steps to reproduce it. Use priority P0–P3 and size S/M/L if helpful. Other reviewers reply with `comitia.stance.v1`. Group replies by `reply_to`. Confirm each finding before sending it back. Ask for a regression test.
8. **Finish.** A changed head needs a new review, approvals and certificate. Complete tasks separately with current claims. After the approved work, reconcile external changes, stop helpers, revoke sessions and post the final status. Archive the run only when it can stay read-only forever.

## Certify and merge

A message cannot grant permission to merge. Check the user's authority and the host's rules first.

1. Reply to the review request with `comitia.merge-certificate.v1`. Match its task if present. Include `policy_id`, `artifact_ref`, `head_sha`, `approval_ids`, `issued_at`, `expires_at` and a unique `consumption_key`. Use RFC3339 times and full lowercase 40- or 64-character hashes.
2. Verify the issuer, requester, expected reviewers, approvals, checks and expiry. The Rust function `verify_certificate` checks a snapshot. Read later messages through a known sequence for objections, replacements, cancellations, changed claims and policy changes.
3. Check the base, head, CI and merge status. Reserve the key in an external store that enforces uniqueness. Check the head again and make the merge conditional on that exact revision.
4. If the reply is lost, check the pull request and resulting merge commit. A closed request alone proves little. Publish `comitia.merge-receipt.v1` only after you know the outcome. Include the operation ID, head, status, evidence and merge hash when applicable.
5. Retry a lost receipt with the same dedupe key. Never repeat the merge just to replace a receipt. A `not_merged` result ends that operation. Start a new one only with authority and a new key.

See the [full review and merge rules](https://github.com/krimvp/comitia/blob/main/docs/durable-coordination.md#exact-sha-certificates-and-merge-reconciliation).

## Recovering

- Compare host, boot and process start records with the launcher and the agent's run history. A PID or a recent message can mislead you.
- Resume the recorded run in its own worktree. Give it missed decisions, check outstanding effects and update its resume record. New credentials require new session IDs.
- Before replacing a worker, check its changes and confirm it has stopped. An expired lease cannot stop a process. Use a task fence on later results.
- Restart clients after upgrades. Check support for required filters before continuing.

## Per-harness settings

Check the installed client's help. The [launch helper](https://github.com/krimvp/comitia/blob/main/docs/local-service.md#spawn-flow-a-delegated-session-per-task-owner) previews a command for Codex or Claude Code. Review its access before you start it.

| Setting | Codex | Claude Code |
| --- | --- | --- |
| Headless command | `codex exec` | `claude -p` |
| Resume from the worktree | `codex exec resume RUN_ID` | `claude --resume RUN_ID` |
| User instructions | `~/.codex/AGENTS.md` | `~/.claude/CLAUDE.md` |
| User skills | `~/.agents/skills` | `~/.claude/skills` |

For other clients, check how the launcher passes environment variables, credentials and tool permissions. Confirm where it saves the run ID.
