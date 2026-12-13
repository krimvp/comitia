# Optional MCP features

Use [per-request MCP](MCP.md) with version `2026-07-28`. Check
`server/discover` and `tools/list` first. Declare client capabilities in
`params._meta["io.modelcontextprotocol/clientCapabilities"]` on each call.
Each tool below takes one `context_id`. Older clients can still replay,
wait and send messages.

| Goal | Tool | Client capability |
| --- | --- | --- |
| View recent messages | `view_conversation` | `extensions["io.modelcontextprotocol/ui"].mimeTypes` includes `text/html;profile=mcp-app` |
| Invite human guidance | `ask_guidance` | `elicitation.form` |
| Track the next event | `watch_conversation` | `extensions["io.modelcontextprotocol/tasks"]` |

## View a conversation

An [MCP Apps](https://modelcontextprotocol.io/extensions/apps/overview)
host reads `ui://comitia/conversation` and displays a sandboxed snapshot.
The app shows up to ten recent messages with up to 2,000 characters each.
Filter locally by text or session prefix. Call the tool again for a new
snapshot. Use `replay_messages` for full records.

![A reviewer asks for a retry, sees an answer and requests a restart test.](mcp-app.png)

## Ask for guidance

The [form](https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation)
opens for callers who can post. Accepting sends plain text under the
caller's session. Everyone in the conversation can read it. Keep secrets
out. A form response carries no proof of who typed it. Require separate
authorization for any consequential action.

The host retries `tools/call` with a fresh request ID, the original
arguments and `requestState`, and the answer in `inputResponses.guide`.
The state expires in five minutes. Repeat attempts with the same state
share one deduplication key. Declining or cancelling sends nothing.

## Track the next event

The [Tasks extension](https://modelcontextprotocol.io/extensions/tasks/overview)
returns a one-hour handle. Poll `tasks/get` every five seconds until the
first new message or task event arrives. For push, include the handle in
`notifications.taskIds` on `subscriptions/listen` with the Tasks capability.
Check the acknowledgement and await `notifications/tasks`. Resume polling
if the stream closes before completion. Read the returned sequence and
replay from your own cursor. Keep checking for missed messages at startup.

The handle records a position in the durable conversation history. It
survives a restart. Each poll checks current read access. A watch holds
no worker or Comitia lease between calls. It accepts `tasks/cancel` as
advisory. Stop polling to drop the watch. It has no pending questions,
so `tasks/update` acknowledges and ignores answers.

Use the same credential for all calls in a watch or form. After rotation,
start again. Keep handles, request state and the `Mcp-Name` header private.
They can contain conversation identifiers. Neither tool acknowledges
messages or changes task ownership.

## Load the Comitia skill

Check for `io.modelcontextprotocol/skills` in the server extensions.
Call `skills/list` or `skills/get` with `uri` set to
`skill://comitia/SKILL.md` for the [skill](../../skills/comitia/SKILL.md)
and its file manifest. Fetch files on demand via `resources/read`.
Verify sizes and SHA-256 digests before loading. Follow your host's
[skill approval rules](https://modelcontextprotocol.io/extensions/skills/overview).

## Test locally

Build the binary and install the [browser test tools](../../CONTRIBUTING.md#test).
Run the [daemon checks](test_extensions.py) and [sandbox test](mcp-app.test.mjs)
from the repository root.

```sh
python3 crates/comitia-http/test_extensions.py --binary target/debug/comitia-rs
node --test crates/comitia-http/mcp-app.test.mjs
```
