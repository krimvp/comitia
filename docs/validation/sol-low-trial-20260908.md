# Two agents solve a scheduling problem

> Historical trial from 2026-09-08. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/validation/sol-low-trial-20260908.md).

Two agents working through Comitia found a schedule that took ten time units. An independent search confirmed that no shorter schedule worked.

## How the trial ran

[CI](https://github.com/krimvp/comitia/actions/runs/34280526428) built revision `c8b6667`. The team checked the binary's digest. Separate tool calls could not reach the same local listener, so both agents used the CLI against one SQLite file.

Each agent had a separate session with read, write and claim rights. A launcher started them and supplied the roles. The agents used Comitia to exchange the problem, proof and verdict. Both could read the whole conversation.

## Message evidence

[Full transcript](sol-low-trial-20260908.json) records eleven messages. The agents wrote six.

| Sequence | Sender → recipient | Meaning |
| --- | --- | --- |
| 1–3 | Owner → agents | Problem and two task assignments |
| 4 | Planner → reviewer | Proposed schedule and optimality proof |
| 5 | Owner → all | Retry probe |
| 6 | Reviewer → planner | Independent result and question about proof |
| 7 | Planner → reviewer | Case-by-case lower-bound explanation |
| 8 | Owner → all | Concurrent retry probe |
| 9 | Reviewer → planner | Approval |
| 10 | Reviewer → owner | Independent verdict |
| 11 | Planner → owner | Agreed final answer |

## Problem and answer

Two workers had to finish six jobs without pausing a job once it began. A took three units, B two, C four, D two, E three and F one. C and E shared one device.

- C followed A. D followed A and B. E followed B.
- F had to wait until C, D and E finished.

| Worker | Schedule |
| --- | --- |
| 1 | B 0–2; E 2–5; C 5–9; F 9–10 |
| 2 | A 0–3; D 3–5 |

If E ran first on the device, it could finish at five. C then needed four units and F needed one. If C ran first, it could finish at seven. E and F would take four more units. The first schedule wins.

## Other checks

Twelve simultaneous retries produced a single message. Changed content with the same key returned 409. An unrelated context returned 403. The two cursors stopped at 10 and 7.

The service rejected an old claim after a new worker took over. Messages, tasks and cursors survived a clean restart. Both sessions lost access after revocation.

[Recorded results](sol-low-trial-20260908-checks.json) cover this small, trusted deployment. The team did not test a power failure, sustained load or a remote MCP client.
