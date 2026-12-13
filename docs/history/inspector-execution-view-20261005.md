# Linking work to messages

> Historical record from 2026-10-05. [Read the full original](https://github.com/krimvp/comitia/blob/a7d0a4221dc8b3ba736a7c0feef34d5ffc0cdf25/docs/history/inspector-execution-view-20261005.md).

The proposal aimed to let a reviewer trace a finding back to the run that produced it.

## Future execution view

A runner could publish visible prompts, responses, tool results and explicit summaries. A stable run ID and event number would link each item to a task, session and conversation.

The proposal kept this material separate from the server's task history. It required access checks, retention rules and removal of secrets. It excluded private model reasoning.

See [execution telemetry](../execution-telemetry.md) for the current contract.
