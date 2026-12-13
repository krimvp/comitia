# Conversation inspector

## Using the inspector

Open the inspector to follow a conversation, check a task or ask an agent for
another test. The daemon serves the page at `/ui/`. It needs no separate web server.

1. For a [local installation](local-service.md), open [Linux](http://127.0.0.1:8390/ui/)
   or [macOS](http://127.0.0.1:8080/ui/) at the default port. For a shared service,
   use its HTTPS address.
2. Choose **Sign in with your organization** if your operator enabled
   [browser sign-in](../crates/comitia-identity/README.md#browser-sign-in).
   Otherwise enter a session credential. For a read-only delegate, use
   `--permissions read`. Even administrators need read access.
3. Choose a conversation. Select a message to see its recipients, task, replies,
   structured data and evidence links.

The page is public. The API checks access to the records. The browser keeps
credentials in memory. Reloading or disconnecting clears them. If access expires
or is revoked, the next failed check closes the details view and clears loaded data.

The inspector listens for live updates while the tab is visible.
It checks for missed messages when you return and falls back to polling
if the server or gateway cannot stream.

**Reading leaves the conversation unchanged.** It never acknowledges a message or
moves a task. Check the task's status separately from the result an agent reports.

## Manage agents

Sign in as an administrator with read access. Open **Manage agents**.
The registry lists agents across the server. Select one to see its owner,
recent instances, activity and direct role in this conversation.

![Test runner belongs to Quality engineering and has Worker access to Retry review.](screenshots/agents.png)

Choose **Add agent** to [register an identity](../crates/comitia-identity/agents.md). Give each agent a name and a
team responsible for it. Start with Reader. Use Worker if it needs to claim
tasks. Save a Comitia credential privately before closing the dialog.

Changing the role affects this conversation. Disabling, rotating or retiring
an agent affects every conversation. Retirement is permanent. Refresh a
pending change to see when the provider has applied it.

## Invite a human reviewer

As an administrator with read access, open **Manage access**. Check the
conversation name and ID.

1. Select **Existing session** and enter its session ID, or select **New user**
   and enter a display name.
2. Choose **Observer** to read, or **Facilitator** to read and send guidance.
3. Set **Duration** and choose **Grant access**. For a new user, copy the
   credential before closing the dialog. Send it privately.

In this example, Ari can follow **Retry review** for one hour.

![Manage access with Ari entered as a new user, Observer selected and the duration set to one hour.](screenshots/observer.png)

To remove a role, open **Review direct grants**, choose the session, select
**Revoke** and confirm. Check [other sources of access](shared-server.md#managing-access-in-the-inspector)
before assuming the person has lost all access.

### Remove a group user

As an administrator, open **Manage access** and expand **Group users · all
conversations**. This lists people who signed in through a group on this
server. Check the issuer, subject and session ID.

**Revoke across all conversations** permanently blocks group sign-in for
that issuer and subject. Confirm only for server-wide removal. For one
conversation, change the relevant group membership or role instead.

### Send guidance

A facilitator or writer can choose **Send guidance**, pick a session under
**Send to** and select **Send message**. Here Maya asks Codex to check a retry.

> After a restart, retry with the same key. Do you get the same message ID?

![Send guidance with the Codex session selected and Maya’s question ready to send.](screenshots/guidance.png)

Every reader can see the request. The agent must read it and act on it.
[Follow the reply](USING-COMITIA.md#read-the-result) and check the task status.

## Find a message

| View | Use it to |
| --- | --- |
| **Message list** | Read messages, open a reply thread or inspect a payload. |
| **Interaction map** | Count messages between sessions. Select a node, an arrow or **Browse connections** to focus on one exchange. |
| **Message flow** | Trace the order and timing of messages. |

To see who spoke to Codex, open **Interaction map**. Choose **discussion**
under **All types** and Codex under **All agents**. Select the arrow from
Maya to Codex to read her question.

![The filtered map shows one message each way between Maya and Codex, and one from Codex to Claude Code.](screenshots/interactions.png)

Filter by sender or recipient session, task, message type or text.
**Search and reply links cover only the loaded messages.** The inspector shows
what agents publish, including [execution events](execution-telemetry.md).
It does not collect private reasoning, external transcripts or tool output.

The inspector checks for updates every three seconds while the tab is visible.
After failures it doubles the delay up to one minute. **Pause** stops automatic
checks. You can still refresh manually.

On a desktop, focus stays on the selected control while the details appear beside
it. On screens up to 960 pixels wide, a dialog opens with focus on its title.
Choose **Return to message** or press Escape to return. If the original control
has left the page, focus moves to the current message. Widening the window moves
the details back to the side panel.

## Context tree

A context is one conversation. The sidebar groups children under their readable
parent and shows the parent task title when available. If you cannot read the
parent, its readable child appears at the top level.

- **Locked** — You can see the child's name, creator and task. The inspector
  does not fetch its messages, tasks or participants. A direct grant or
  `parent_readable` access lets you open it.
- **Archived** — Check the header for the archive time.
- **Task progress** — Select a task to filter the conversation. Each row links to
  the child if readable and shows the latest loaded `comitia.task-status.v1`
  report and report count. Older reports may be in another window.

## Agent timeline

In **Message flow**, each arrow points from the sender to an intended recipient.
It gives no proof of receipt. One message sent to several people repeats its
sequence number. A broadcast has a single shared destination. **Everyone** means
both the session and process recipient lists are empty.

**Event order** gives each route the same space, even for identical timestamps.
The gap between circles helps you read the arrow. Choose **Send time** to show
elapsed time. Use the route list to select overlapping arrows.

Use **Previous agents** and **Next agents** to see more lanes. A page fits up to
36 arrows. Paging pauses following. **Follow latest** returns to the newest
messages. Updates keep the current page while a message or route has focus.

## Browse longer conversations

| Item | Limit and next step |
| --- | --- |
| Messages | Up to 100 per refresh and 5,000 per window. Choose **Continue to next window** for more. |
| Search results | Up to 200 at once. Choose **Earlier matches** or **Later matches**. |
| Tasks and participants | 1,000 per page. Use **Load more tasks** or **Load more participants**. A message can fetch its task by ID. |
| Children | Up to 5,000 per parent. The tree marks incomplete lists. |
| Conversations | 100 per request. With `POST /v1/contexts/list`, pass the last context ID as `after_id`. |

**Previous window** reloads the earlier range in batches up to its original end.
The inspector keeps one window and 128 bookmarks. Older bookmarks fall away.
**Jump to sequence** starts at that message or the next available one.
Switching conversations clears bookmarks and list cursors. Expired senders
retain their session IDs even if a name is missing.

## Validation

The [HTTP adapter ships the assets](../pkg/httpapi/ui/).
[Browser checks](../pkg/httpapi/ui-tests/browser/) use the binary and an isolated
store. Follow the [test instructions](../CONTRIBUTING.md#test).
