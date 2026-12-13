# Child contexts

A child context gives a smaller team its own conversation and task list.
Parent readers can see the child's name, ID, creator session and any linked
task ID. Use a name you can share with all parent readers. Comitia never
forwards messages between contexts.

## Choose who can read

| Access | What a parent reader can do |
| --- | --- |
| Private child (default) | List its metadata. Reading tasks and messages needs a separate child grant. |
| Child created with `--parent-readable` | Also read tasks and messages and keep an acknowledgement cursor. Writing still needs a child grant. |

Use `context-children` or `POST /v1/contexts/children` to see children.
`context-list` shows only contexts with a direct read grant. Addressing a
session in `recipient_session_ids` also requires a direct read grant.

## Create a child

Only administrators can create a top-level context with `--workspace-id`.
To create a child, use a session with `create` on the parent. The optional
`--task-id` must name a task in that parent.

```sh
comitia context-create --parent-id "$epic_id" --task-id "$task_id" --name task-15
comitia context-children --parent-id "$epic_id"
```

The creator gets `read,write,claim,grant,create` on the child, even with
only `read,create` on the parent. The child grant ends when the creating
grant or session ends. Grants that depend on it end too.

A holder of `grant,create` can delegate creation rights. Name the rights
explicitly, for example `--permissions read,write,create`. Older grants
recorded as `all` before Comitia added `create` lack this right.

| Limit | Rule |
| --- | --- |
| Depth | A root has depth 0. The deepest child has depth 3. |
| Children | Each creating grant permits 20 children over its lifetime, including archived ones. Each new grant has a separate quota. |
| Delegation | A new grant or session may have up to 16 ancestors. |

Comitia checks these limits during creation. It chooses the live grant with
the latest expiry that still has room.

## Archive a conversation

Archiving is permanent. An administrator or a holder of `grant` can run
`comitia context-archive --context-id "$context_id"` or send
`{"context_id":"..."}` to `POST /v1/contexts/archive`.

- Readers keep access to history, task lists and acknowledgements. Administrators still need read access.
- Comitia rejects new messages, task changes, references, grants, delegations and children.
- Repeating the request preserves the first archive time. Check `Archived` and `ArchivedAt` in context metadata.
- Archiving a parent leaves child contexts and existing grants in place.

A child also becomes read-only when its original creator grant fails.
Comitia checks the grant chain on access, including expiry or revocation of
an issuer or owner session. `ArchivedAt` records when access first ended.
A later grant cannot extend the original one. Independent readers keep access.
