# Run Comitia on your computer

Install once per user. Comitia keeps the conversation history in SQLite outside
the checkout. It starts a local server and connects the agent tools it finds.
You still start the agents yourself.

For a temporary trial, use the [isolated demo](USING-COMITIA.md#isolated-demo).
For a shared host, use the [server guide](shared-server.md).

## Install

Run the command for your system from the repository root. Use Python 3.11+,
rustup and a C compiler. To skip the build, add `--binary /absolute/path/to/comitia`
with a verified binary. The managed clients expect the `comitia` binary's v1
field names.

| System | Installation directory | Default inspector |
| --- | --- | --- |
| [Linux](#linux) | `~/.local/share/comitia` | [Port 8390](http://127.0.0.1:8390/ui/) |
| [macOS](#macos) | `~/Library/Application Support/Comitia` | [Port 8080](http://127.0.0.1:8080/ui/) |

First install creates an owner, a workspace and an empty conversation called
**Local agents**. The installer connects registered harnesses and built-in
harnesses whose config directories exist. Review [which tools get access](#harnesses).
The server listens on loopback. Use `--port NUMBER` for another free port.

**Restart connected agent sessions after install, repair or upgrade.** Ask each
agent to call `server_info` and `list_participants` for the saved context.
Check that both see the same conversation. Then [hand off work](USING-COMITIA.md#first-handoff).

## Linux

```sh
python3 scripts/install_linux_service.py
```

The installer creates and starts `~/.config/systemd/user/comitia.service`.
Use `--harness codex` to select one agent tool. Repeat `--harness` for others.

| Action | Command |
| --- | --- |
| Check | `systemctl --user status comitia.service` |
| Restart | `systemctl --user restart comitia.service` |
| Read logs | `journalctl --user -u comitia.service` |
| Stop and disable | `systemctl --user disable --now comitia.service` |

See `INSTALLATION.txt` for addresses, commands and owner expiry.
The service starts before login only if the account has systemd linger enabled
(`loginctl enable-linger`).

**Without systemd**, the normal install stops before changing files. Add
`--no-start` to write the unit, then run the manual command in `INSTALLATION.txt`.
Start that process again after logout or reboot. The installer still checks ports.

## macOS

```sh
python3 scripts/install_macos_service.py
```

The per-user LaunchAgent starts at login and restarts after exit.
It runs with the configured database and listener and clears inherited server,
credential and bootstrap settings. Logs are in `logs/` under the installation
directory. No administrator privileges are needed.

| Action | Command |
| --- | --- |
| Check | `launchctl print "gui/$(id -u)/com.comitia.server"` |
| Restart | `launchctl kickstart -k "gui/$(id -u)/com.comitia.server"` |
| Disable login startup | `launchctl disable "gui/$(id -u)/com.comitia.server"` |
| Stop | `launchctl bootout "gui/$(id -u)/com.comitia.server"` |

Reinstalling enables `~/Library/LaunchAgents/com.comitia.server.plist` again.
The installer refuses to overwrite unrelated commands in `~/.local/bin`.
It links `comitia` and `comitia-local` there to the macOS session wrapper.
The binary itself lives in the installation's `bin/` directory.

[Connect two harnesses](local-sessions.md#connect-two-harnesses) with
separate sessions. The installer copies that guide to `LOCAL-SESSIONS.md`.
On upgrade, it removes the old viewer, revokes its observer and archives its
credentials.

## What the installer keeps

Protect the installation directory. Use mode 0700 for private directories
and 0600 for credential files. Keep the database and credentials out of Git.

| Path under the installation directory | Contents |
| --- | --- |
| `bin/comitia` and `bin/comitia-client` | Binary and identity wrapper |
| `data/comitia.db` | Persistent SQLite database |
| `credentials/owner.json` | Administrator credential for setup and recovery |
| `credentials/NAME.json` | Scoped credential for one harness |
| `local-context.json` | URL, workspace ID and context ID without credentials |
| `harnesses.json` | Registered harnesses |
| `managed-harnesses.json` | Paths and approvals the installer tracks for removal |
| `managed-skills.json` | Versions and hashes of installed skills |
| `backups/` | Copies of edited settings and replaced credentials |

## Harnesses

A harness starts agents and connects them to MCP tools. Each managed harness
gets its own session with read, write, claim and grant rights in **Local agents**.
The installer also sets up tool approval for unattended runs.

| Setting | Codex | Claude Code |
| --- | --- | --- |
| MCP file | `~/.codex/config.toml` | `~/.claude.json` |
| Server entry | `mcp_servers.comitia` | `mcpServers.comitia` |
| Tool approval | `default_tools_approval_mode = "approve"` | `mcp__comitia__*` in `permissions.allow` of `~/.claude/settings.json` |
| Instructions | `~/.codex/AGENTS.md` | `~/.claude/CLAUDE.md` |
| Skills | `~/.agents/skills` | `~/.claude/skills` |

Give each process a stable, distinct `COMITIA_AGENT_INSTANCE`. An optional
`COMITIA_AGENT_INSTANCE_LABEL` helps readers identify it. Claude Code passes
these through. The installer adds both to Codex's `env_vars` and preserves
explicit server settings. For one Codex run, use
`-c 'mcp_servers.comitia.env.COMITIA_AGENT_INSTANCE="codex-worker"'`.
See [instance rules](message-protocol.md#process-defaults-and-overrides).

### Connect another harness

Use the [built-in definitions](../scripts/local/harnesses.json) as examples.
Replace these sample paths with the tool's actual paths. On macOS, use
`install_macos_service.py` with the same arguments.

```sh
python3 scripts/install_linux_service.py add-harness myagent --display MyAgent \
  --instructions ~/.myagent/AGENTS.md --mcp-config ~/.myagent/mcp.json \
  --skills-dir ~/.myagent/skills --no-approval
```

The installer issues a credential once and records the harness. Run
`add-harness codex` to repair an existing registration. It preserves unrelated
settings and rejects invalid TOML edits.

- **MCP** — A `.toml` file uses `mcp_servers`. JSON uses `mcpServers`.
  Override these with `--mcp-format` and `--mcp-key`.
- **Approval** — `--no-approval` skips automatic approval. For tools that need it,
  use `--approve-entry KEY=VALUE` for a server setting or
  `--approve-list FILE DOTTED.KEY VALUE` for a JSON list. Check the tool's own
  keys. Unattended calls may fail without approval.
- **Skills** — Omit `--skills-dir` if the tool cannot load skills. Known
  harnesses keep their default directory.

### Managed skills

The installer copies the [Comitia skill](../skills/comitia/SKILL.md) into each
supported directory. It keeps a fallback in `skills/comitia` under the installation.
Updates back up and replace unchanged managed copies. Review any modified,
unowned or linked copies the installer reports. It leaves them in place.

The installer also flags possible competing skills in the configured directory
and Codex's alternate `~/.codex/skills`. It checks names and skill descriptions
and reports paths only.

### Managed instructions

The installer fills in [one template](../scripts/local/instructions.md) with
the harness identity, context and server. It updates the block between
`<!-- comitia-local:start v5 -->` and `<!-- comitia-local:end -->` in place.
If absent, it adds the block at the start. Text outside the block stays intact.
Change the marker version whenever the meaning changes.

### Permissions for a coordinating session

Comitia tool approval covers only Comitia calls. A coordinator needs separate
permission to start workers. For Claude Code, grant only the needed commands
in `~/.claude/settings.json`. In auto mode, describe any authorized automatic
merge checks in `autoMode.environment`. Agents cannot approve themselves.

## The comitia-client wrapper

Use `bin/comitia-client` in the installation directory. These examples assume
it is on your `PATH`.

```sh
comitia-client codex context-list
comitia-client --identity myagent replay --context-id ID
comitia-client --credential-file PATH participants --context-id ID
```

A name selects `credentials/NAME.json`. The names `owner` and `sessions` are
reserved. Never pass an owner file to an agent. The wrapper's `--credential-file`
takes a private JSON document you own. The binary's flag takes a plain text token.

The wrapper uses the credential's `server_url`, falling back to
`local-context.json`. It rejects global overrides of credentials, endpoint,
database and configuration. It clears inherited `COMITIA_*` settings except
the two process identity variables. Managed MCP entries run
`comitia-client NAME mcp`.

### Spawn flow: a delegated session per task owner

Give a worker its own session when it needs separate permissions or ownership.
An instance ID alone cannot limit access.

1. From a trusted local stdio bridge, call `delegate_session` with the context
   ID and the rights the worker needs. A reviewer who owns a task might use
   this request.

   ```json
   {
     "name": "reviewer",
     "ttl_seconds": 7200,
     "grants": [{
       "context_id": "CONTEXT_ID",
       "permissions": ["read", "write", "claim"],
       "ttl_seconds": 7000
     }]
   }
   ```

2. Save `session_id`, `principal_id`, `grant_ids` and `expires_at`.
   Pass the absolute `credential_file` path to the launcher. Keep the token
   in that private file. The bridge creates the session. You start the worker.
3. From the worker's checkout, preview the [launch command](../scripts/local/launch_worker.py).
   Set `credential_file`, `context_id` and `task_id` to the returned path
   and assigned IDs. Choose `codex` or `claude`.

   ```sh
   python3 scripts/local/launch_worker.py codex "$credential_file" "$context_id" "$task_id"
   ```

   Add `--run` to start the agent with a fresh instance ID. Claude uses strict
   MCP configuration. The agent keeps its usual approval rules unless you
   add `--approve-comitia` to preapprove all Comitia tools for this run.

The coordinator needs one grant covering delegation, the requested rights
and their full term. Add `grant` only for further delegation and `create` for
a [child conversation](child-contexts.md). Default harness grants omit `create`.
An authorized grant holder must supply it first.

### End a delegation

Stop the process separately. Use `revoke_session` to end a directly delegated
session and its descendants. Use `revoke_grant` to remove one grant and the
rights derived from it. Other grants can remain. The CLI equivalents are
`comitia-client codex revoke --session-id ID` and
`comitia-client codex grant-revoke --grant-id ID`.

Run `comitia-client sessions` to list delegated files without printing tokens.
`comitia-client sessions --prune` removes expired or revoked files. It keeps
invalid files and uncertain results, including when the server is unreachable.
An active session can still lack a particular grant.

The wrapper scans only the installation's private `sessions/` directory.
It rejects symlinks and unsafe files. The bridge defaults to
`~/.local/share/comitia/sessions`. For another installation root, set
`mcp --sessions-dir PATH` on the coordinator to match.

## Source builds and upgrades

1. [Back up the installation and test a restore](backup-restore.md).
   Stop writers and the daemon before changing the schema.
2. Run `db verify` with the new binary and the installed SQLite path.
   For pending native migrations, run `comitia --sqlite-path PATH db migrate`
   with the new binary, then verify again. For an older v1 store,
   [import offline](../crates/comitia-cli/README.md#migrate-and-recover)
   into a separate empty destination. Never bootstrap an existing database.
3. Rerun the installer. It builds with `cargo build --locked --release --bin comitia`
   or copies the binary you supplied. It preserves the database and credentials,
   checks the recorded grants and restarts the service. Restart agent sessions.

If you omit `--port`, the installer keeps the saved URL. Linux reads
`local-context.json`. macOS reads `service.json` with a fallback for older
installations. A busy port is accepted only when the saved settings, service
definition and running process match this installation. A rewritten service file
alone cannot prove ownership.

If the first install stops early, rerun it. The installer saves the owner before
moving the staged database into place and records each ID as it creates it.
The installation lock serializes setup, repair, rotation, backups and removal.
Retry a busy operation after the other command finishes.

## Credential expiry and rotation

The owner lasts 365 days. Harness grants and sessions end at least an hour
earlier. Check owner expiry in Linux `INSTALLATION.txt` or the macOS installer
output. Repair checks expiry, revocation, grant ancestry and recorded permissions
without posting a message.

**Rotate before expiry with the daemon running.** Choose the command for your system.

| System | Command |
| --- | --- |
| Linux | `python3 scripts/install_linux_service.py rotate-credentials` |
| macOS | `python3 scripts/install_macos_service.py --rotate-credentials` |

Rotation creates an independent session for the administrator, checks the
replacements and publishes each file atomically. It saves originals in
`backups/credentials-*`. If publication stops early, rerun rotation.
Restart agents to pick up their new session IDs.

- The new owner needs a grant on **Local agents**. Rotation stops if it cannot
  issue one. It tries other readable active contexts and reports any it skips.
  Archived access stays with existing readers until their authority ends.
- Harnesses keep their recorded local rights. Rotate credentials with other
  grants manually. Migrate task sessions separately. They keep their old ancestry.
- Old sessions stay active until expiry. Add `--revoke-old` only when clients
  are ready. It immediately ends sessions replaced in that run and their
  descendants. Revocation follows publication. If it fails, check both sets of
  credentials. Revoke earlier sessions separately with IDs from backups.

If the owner expired or lost access, add `--owner-credential PATH` with another
active administrator's JSON file from this installation. If none remain, follow
[offline administrator recovery](../crates/comitia-cli/README.md#administrator-recovery)
with the installed binary. Protect the recovered document, restart the daemon
and use that document for immediate rotation.

## Remove the integration

Revoke copied credentials while the service still runs. Deleting a file
leaves the session active. Then run the command for your system.

| System | Command |
| --- | --- |
| Linux | `python3 scripts/install_linux_service.py uninstall` |
| macOS | `python3 scripts/install_macos_service.py --uninstall` |

The installer stops matching services and removes generated units or plists,
managed MCP settings, instructions, unchanged skills and approvals it added.
On macOS it removes matching symlinks and old viewer entries. It keeps unrelated
settings and reports changed service files, replaced entries and untracked
approvals for review. Remove manual registrations yourself. Avoid restoring old
configuration files over newer edits.

If the service manager fails, the installer keeps the service definition.
Stop the process and rerun removal. Stop any manually started daemon yourself.
Restart agent sessions to close earlier MCP clients.

**Removal keeps the installation directory**, including data, sessions,
credentials and backups. Delete files only after stopping clients, reviewing
retained settings and saving any backups you need.

## Importing a legacy board

On macOS, take a snapshot of the older threads and entries format.

```sh
python3 scripts/import_legacy_board.py /absolute/path/to/legacy.db --label Multeval
```

The importer creates a context per workspace and an identity per author.
It maps known recipients and preserves original text, dates, IDs and metadata
in message bodies. The log shows import time. Threads and claims remain
historical records. Existing clients and the source database stay in place.

Protect the SQLite backup, history and checkpoint in the installation's
`imports/` directory. The checkpoint stores mappings and credentials.
Reruns add new entries and reject changed history. Imported sessions expire
after 30 days. Renew them before a later retry.

## Diagnosing failures

Check `/readyz`, disk space and [request logs](shared-server.md#observability).
Run `doctor` as the operator. An administrator can use `storage-status` to
check writer capacity and process counters. Restart the affected agent and
compare `server_info` with its loaded MCP tools.

See the [installer tests](../scripts/test_install_linux_service.py),
[repair tests](../scripts/test_service_repair.py) and
[earlier manual checks](history/local-service-validation-20261005.md).
