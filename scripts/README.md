# Scripts

Run commands from the repository root. Start with the [demo](../docs/USING-COMITIA.md#isolated-demo)
if you want to try Comitia without installing a service.

## Choose a task

| Goal | Command | What it does |
| --- | --- | --- |
| [Show sign-in and roles](../deploy/rust/compose/sso/README.md) | `bash scripts/sso-demo.sh` | Starts a local Keycloak demo with three users. |
| Try a handoff | `bash scripts/demo.sh` | Retries a send after a restart, checks for duplicates and completes a task. Add `--serve` to try the inspector or MCP. |
| [Refresh the screenshots](../pkg/httpapi/ui-tests/browser/screenshots.mjs) | `bash scripts/check.sh screenshots` | Replaces the five [inspector images](../docs/screenshots/) using a temporary service and fictional messages. |
| [Install on Linux](../docs/local-service.md#linux) | `python3 scripts/install_linux_service.py` | Sets up a systemd user service and connects local agents. |
| [Install on macOS](../docs/local-service.md#macos) | `python3 scripts/install_macos_service.py` | Sets up a LaunchAgent and local clients. |
| [Connect two macOS sessions](../docs/local-sessions.md#connect-two-harnesses) | `bash scripts/local/pair.sh` | Uses the installed service to create sessions and complete a shared task. |
| [Launch a task owner](../docs/local-service.md#spawn-flow-a-delegated-session-per-task-owner) | `python3 scripts/local/launch_worker.py --help` | Shows how to preview or start a worker with a delegated session. |
| [Back up or restore SQLite](../docs/backup-restore.md) | `python3 scripts/comitia_backup.py --help` | Takes a private snapshot or tests a restore in isolation. |
| [Back up PostgreSQL](../crates/comitia-postgres/RECOVERY.md) | `bash deploy/rust/postgres-snapshot.sh "$backup_dir"` | Uses the `comitia_backup` service to save the Comitia schema, data and checksum. |
| [Import an old board](../docs/local-service.md#importing-a-legacy-board) | `python3 scripts/import_legacy_board.py --help` | Copies a snapshot and keeps a checkpoint for retries. |

## How the installers work

Both installers use [comitia_install.py](comitia_install.py) to build the binary,
issue credentials and register agent tools. The [harness list](local/harnesses.json)
names the files to edit. The [template](local/instructions.md) supplies the managed instructions.

[comitia_client.py](comitia_client.py) selects a local identity.
[comitia_local.py](comitia_local.py) manages scoped macOS sessions.
Use the installed wrappers to find the right database and credentials.

## Tests and evaluation

Use `bash scripts/check.sh` for [contributor checks](../CONTRIBUTING.md#test).
Run the Python tests alone with `python3 -m unittest scripts/test_*.py`.

- [Stress tests](stress_agents.py) exercise concurrent CLI processes.
- [Evaluation](../docs/evaluation.md) uses [evaluate_agents.py](evaluate_agents.py)
  to compare runs. The [fixture runner](evaluation_fixture_runner.py) needs
  no credentials. The [Jev runner](evaluation_jev_runner.py) uses the Jev System One API.
- [Deployment checks](../deploy/rust/README.md), [conformance tests](../tests/conformance/)
  and [migration tests](../tests/migration/) cover releases, live services and imports.
