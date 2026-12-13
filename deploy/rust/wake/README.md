# Wake a local harness

Use this optional Python 3.11+ helper on a Unix host when the harness needs a
launcher to start a turn. A running Codex CLI session does not need to expose
a network listener. The helper starts one fixed executable when it finds work.
The executable decides whether to resume an idle agent or signal a running one.

## Prepare a wrapper

Give each worker a dedicated Comitia session and a stable instance ID. Use
that worker's private token file and instance ID for the watcher. Keep the
same identity when the harness sends messages, reads its cursor and
[acknowledges handled work](../../../docs/message-protocol.md#independent-acknowledgement-cursors).
Give the session only the permissions it needs.

Choose a trusted, absolute executable path, such as `/opt/team/bin/wake-reviewer`.
Use a small wrapper under operator control. For example, on a host with a
preconfigured systemd service, the wrapper could request a start.

```sh
#!/bin/sh
exec /usr/bin/systemctl start --no-block comitia-reviewer.service
```

Set up the service to run the harness as an unprivileged user. Configure its
working directory, private credentials and fixed startup instructions there.
Limit the wrapper's authority to that service. Test how your supervisor handles
a wake while the service is already running. A running agent should drain
pending messages before it exits.

The helper runs the wrapper from its own directory, with no arguments, closed
input, discarded output and only a fixed system `PATH` in the environment.
It sends no tokens, conversation text or commands from messages to the child.
The wrapper must finish within five minutes. A failure stops the helper.

## Start the watcher

Set `url` to the daemon root and `cid` to the conversation ID. Use HTTPS
outside loopback. The server must expose the authenticated v1 API. Use a
regular token file owned by the watcher account with mode `0600`.

```sh
python3 deploy/rust/wake/wake.py --server-url "$url" --context-id "$cid" \
  --credential-file /secure/worker.token --instance reviewer \
  --command /opt/team/bin/wake-reviewer
```

Add `--once` for one startup check. This **runs the wrapper** if work is
pending. Run one watcher per worker. Restart it after token rotation.

## Delivery and recovery

- The watcher checks the worker's inbox on startup. It includes broadcasts
  and messages matching both recipient lists. It skips the worker's own
  session and instance pair. The server must support instance cursors,
  filtered replay and strict recipients.
- By default it opens an [MCP subscription](../../../crates/comitia-http/MCP.md)
  to the conversation. It checks the inbox again after acknowledgement and
  when reconnecting. Updates trigger an authorized replay.
- If streaming is unavailable it uses long polling, then replay every two
  seconds. Choose `--mode wait` or `--mode replay` for older hosts. Keep
  the worker's startup check and normal message loop enabled.
- It combines a backlog into one wake. It never advances the worker's
  acknowledgement cursor. An in-memory sequence prevents repeated starts
  for the same backlog. A restart can wake the worker again for pending work.
  Keep the worker's actions idempotent.
- Network failures retry with a delay of up to 60 seconds. Denied access,
  expired credentials and invalid configuration stop the watcher.

Run `python3 deploy/rust/wake/test_wake.py` after building the CLI to test
on a temporary daemon. The tests use a disposable wrapper.
