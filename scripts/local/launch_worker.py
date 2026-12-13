"""Preview or start one task owner using its delegated Comitia session."""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import stat
import sys
import uuid


def launch_command(harness, client, credential, context, task, instance, approve):
    args = ["--credential-file", str(credential), "mcp"]
    prompt = (f"Use your delegated Comitia session {credential.stem} in context {context}. "
              f"Read task {task}. Claim it before starting work. Report the result in that context.")
    if harness == "claude":
        config = {"mcpServers": {"comitia": {"type": "stdio", "command": str(client), "args": args}}}
        approvals = ["--allowedTools", "mcp__comitia__*"] if approve else []
        return ["claude", "--strict-mcp-config", "--mcp-config", json.dumps(config),
                *approvals, "-p", prompt]
    approvals = ["-c", 'mcp_servers.comitia.default_tools_approval_mode="approve"'] if approve else []
    return ["codex", "exec",
            "-c", f"mcp_servers.comitia.command={json.dumps(str(client), ensure_ascii=False)}",
            "-c", f"mcp_servers.comitia.args={json.dumps(args, ensure_ascii=False)}",
            *approvals,
            "-c", f'mcp_servers.comitia.env.COMITIA_AGENT_INSTANCE="{instance}"', prompt]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("harness", choices=["codex", "claude"])
    parser.add_argument("credential_file", type=Path, help="Absolute file path from delegate_session")
    parser.add_argument("context_id")
    parser.add_argument("task_id")
    parser.add_argument("--run", action="store_true", help="Start the agent. The default prints the command.")
    parser.add_argument("--approve-comitia", action="store_true",
                        help="Preapprove all Comitia tools for this run.")
    args = parser.parse_args()
    credential = args.credential_file
    if not credential.is_absolute() or credential.suffix != ".json":
        parser.error("Use the absolute credential_file path returned by delegate_session.")
    if not all(re.fullmatch("[0-9a-fA-F]{32}", value)
               for value in (credential.stem, args.context_id, args.task_id)):
        parser.error("Use the delegated session filename and the full context and task IDs.")
    root = "Library/Application Support/Comitia" if sys.platform == "darwin" else ".local/share/comitia"
    client = Path.home() / root / "bin/comitia-client"
    instance = f"{args.harness}-{uuid.uuid4().hex}"
    command = launch_command(args.harness, client, credential, args.context_id, args.task_id,
                             instance, args.approve_comitia)
    if not args.run:
        print(f"COMITIA_AGENT_INSTANCE={instance}", shlex.join(command))
        return
    info = credential.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        parser.error("Use a private credential file owned by you.")
    if not os.access(client, os.X_OK):
        parser.error(f"Install the managed client first. Missing executable at {client}")
    env = {k: v for k, v in os.environ.items() if not k.startswith("COMITIA_")}
    env["COMITIA_AGENT_INSTANCE"] = instance
    os.execvpe(command[0], command, env)


if __name__ == "__main__":
    try:
        main()
    except OSError as error:
        raise SystemExit(str(error))
