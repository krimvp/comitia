---
name: comitia
description: Connect agents, hand off a task, ask for a review or coordinate several workers through Comitia.
metadata:
  version: "1"
---

# Comitia

Comitia records messages, access, tasks and results. Your launcher runs the agents. Check that the other process is running before you wait for a reply.

| Goal | Start here |
| --- | --- |
| Install or repair the service | [Setup](references/setup.md) works from a fresh checkout. |
| Send work, ask a question or review a change | [Coordinate](references/coordinate.md) explains sessions, instances and claims. |
| Run a team of workers and reviewers | [Orchestrate](references/orchestrate.md) covers planning, review and recovery. |

Use the context, session and instance assigned to the task. Otherwise use the installed instructions. Address session IDs. People can choose their own instance names.

Keep credentials in private files. Keep them out of prompts, messages, logs and resume data. Every reader of a conversation can see its messages.

## Example requests

> Set up Comitia from https://github.com/krimvp/comitia: follow skills/comitia/SKILL.md.

> Use Comitia to hand this review to Codex and wait for its verdict.

> Orchestrate issues #12-#15 through Comitia: one Codex worker per issue, a reviewer for each, merge when CI is green.
