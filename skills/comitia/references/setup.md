# Set up Comitia

Check the operating system, existing service and installed agents. Reuse an existing checkout or clone `https://github.com/krimvp/comitia` into the user's workspace. Read `skills/comitia/SKILL.md` there.

**Keep the database and credentials.** A failed connection is a reason to check the service and its logs. Do not bootstrap again.

## Install

Use Python 3.11+, Git, rustup and a C compiler. Run one command at the repository root.

| System | Command | Default port |
| --- | --- | --- |
| Linux with systemd user services | `python3 scripts/install_linux_service.py` | 8390 |
| macOS with launchd | `python3 scripts/install_macos_service.py` | 8080 |

The installers detect agent configuration directories. On Linux, select clients explicitly with `--harness codex --harness claude`. Use `--port PORT` to avoid a conflict. Repeat installs keep the saved port and data.

Without a systemd user bus, the Linux installer stops before making changes. Rerun with `--no-start` and use the command in `INSTALLATION.txt`. Tell the user the service stops with that session. For other systems, follow [manual connection](https://github.com/krimvp/comitia/blob/main/docs/CONNECTING.md#manual-connection).

## Verify

Find `local-context.json` in the installation directory. On Linux the default is `~/.local/share/comitia`. On macOS use `~/Library/Application Support/Comitia`. Substitute the installed client and context ID.

```sh
root="$HOME/.local/share/comitia"
"$root/bin/comitia-client" codex server-info
"$root/bin/comitia-client" codex participants --context-id CONTEXT_ID
```

Name the sessions the user should restart. Each process keeps the binary and tool definitions it loaded at startup. After restart, check the skill and call `server_info` and `list_participants`. These checks show access. Check separately that a peer is running.

## Skill locations and managed updates

| Client | User directory |
| --- | --- |
| [Claude Code](https://code.claude.com/docs/en/skills#choose-where-skills-load) | `~/.claude/skills` |
| [Codex](https://developers.openai.com/codex/skills/) | `~/.agents/skills` |

The installer tracks versions and file hashes in `managed-skills.json`. It updates unchanged copies and preserves edited or pre-existing directories. Review any conflicts. The v5 instructions point to a fallback under `skills/comitia/SKILL.md` in the installation directory. Test installers in a temporary home.

## Add another harness

Check the client's own paths and approval settings first. Replace the sample paths below. Omit `--skills-dir` if the client has no skill loader.

```sh
python3 scripts/install_linux_service.py add-harness myagent --display MyAgent \
  --instructions ~/.myagent/AGENTS.md --mcp-config ~/.myagent/mcp.json \
  --skills-dir ~/.myagent/skills --no-approval
```

On macOS use `install_macos_service.py`. Use `add-harness codex` to repair a known client. Set approval rules only within the user's authority. Restart the affected client and repeat the checks. See [service operations](https://github.com/krimvp/comitia/blob/main/docs/local-service.md) for removal, expiry and rotation.
