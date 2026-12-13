"""Documentation contracts and executable recipes. Run: python3 -m unittest scripts/test_docs_onboarding.py."""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(name):
    return (ROOT / name).read_text()


def block(text, marker, language='sh'):
    assert marker in text, f'Missing documented section: {marker}'
    section = text.split(marker, 1)[1]
    match = re.search(r'```' + language + r'\n(.*?)\n```', section, re.S)
    assert match, f'Missing {language} example in {marker}'
    return match[1]


class OnboardingContracts(unittest.TestCase):
    def test_portable_connections_and_demo_handoff(self):
        guide = read('docs/CONNECTING.md')
        for name in ('comitia-client', 'comitia-local', 'demo-mcp', '--server-url', '/mcp', 'Authorization bearer header'):
            self.assertIn(name, guide)
        self.assertNotRegex(guide, r'/opt/comitia|already configured')
        self.assertIn('bash scripts/demo.sh', read('docs/USING-COMITIA.md'))
        self.assertIn('credential-file', guide)
        forwarding = block(guide, '## Manual connection')
        self.assertIn('-L 127.0.0.1:18390:127.0.0.1:8390', forwarding)
        self.assertIn('http://127.0.0.1:18390', guide)
        self.assertIn('["mcp"]', guide)

    def test_schema_rules_have_one_owner(self):
        guide = read('docs/USING-COMITIA.md')
        self.assertIn('message-protocol.md#envelope-contract', guide)
        self.assertNotIn('| schema | required payload |', guide)
        envelope = json.loads(block(guide, '## Addressed messages', 'json'))
        self.assertEqual(envelope['schema'], 'comitia.assignment.v1')
        self.assertTrue(envelope['task_id'])
        self.assertEqual(set(envelope['payload']), {'instructions', 'acceptance_criteria'})

    def test_complete_renewal_pair(self):
        guide = read('docs/task-validation.md')
        self.assertEqual(block(guide, '## Complete lease loop'), 'bash scripts/demo.sh')
        recipe = read('scripts/demo.sh')
        for op in ('tasks/create', 'tasks/claim', 'tasks/renew', 'tasks/complete'):
            self.assertIn(op, recipe)
        self.assertEqual(recipe.count("claim_token:.token"), 2)
        self.assertEqual(recipe.count("lease_version:.task.lease_version"), 2)
        self.assertIn('86400', guide)

    def test_wait_and_prune_capabilities(self):
        for name in ('docs/architecture.md', 'docs/local-daemon.md'):
            text = read(name)
            self.assertNotRegex(text, r'not (?:provide|expose) SSE or long polling')
            self.assertIn('long polling', text)
        text = read('docs/security.md') + read('docs/USING-COMITIA.md')
        self.assertNotIn('planned in #9', text)
        self.assertIn('comitia-client sessions --prune', text)
        self.assertIn('wait_messages', read('docs/local-sessions.md'))

    def test_macos_shared_context_and_configs(self):
        guide = read('docs/local-sessions.md')
        self.assertEqual(block(guide, '## Connect two harnesses'), 'bash scripts/local/pair.sh')
        recipe = read('scripts/local/pair.sh')
        self.assertIn('--context-id "$context_id"', recipe)
        self.assertIn('session_a', recipe)
        self.assertIn('session_b', recipe)
        self.assertIn('[mcp_servers.comitia]', guide)
        self.assertIn('"mcpServers"', guide)
        self.assertIn('task-claim', recipe)
        self.assertIn('"$HOME/Library/Application Support/Comitia/bin/comitia-local"', recipe)

    def test_landing_starts_with_the_agent_setup_prompt(self):
        html = read('site/index.html')
        start = html.split('<section id="start"', 1)[1]
        self.assertIn('Set up Comitia from https://github.com/krimvp/comitia: follow skills/comitia/SKILL.md.', start)
        self.assertIn('docs/local-service.md', start)
        self.assertNotIn('install_linux_service.py', start, 'manual install steps belong in the docs')

    def test_worker_examples_only_preview_the_delegated_session(self):
        session, context, task = (letter * 32 for letter in "abc")
        path = f"/private/demo sessions/{session}.json"
        for client in ("codex", "claude"):
            command = ["python3", "scripts/local/launch_worker.py", client, path, context, task]
            output = subprocess.check_output(command, cwd=ROOT, text=True)
            approval = "--allowedTools" if client == "claude" else "default_tools_approval_mode"
            self.assertNotIn(approval, output)
            self.assertIn(approval, subprocess.check_output(
                [*command, "--approve-comitia"], cwd=ROOT, text=True))
            env, executable, *args = shlex.split(output)
            self.assertTrue(env.startswith(f"COMITIA_AGENT_INSTANCE={client}-"))
            self.assertEqual(executable, client)
            self.assertIn(path, output)
            self.assertIn(task, args[-1])
            self.assertIn(context, args[-1])
            self.assertIn(session, args[-1])

    @unittest.skipUnless(shutil.which('cargo') and shutil.which('jq'), 'requires cargo and jq')
    def test_private_inspector_demo(self):
        import time
        import urllib.request
        with tempfile.TemporaryDirectory(prefix='comitia-inspector-') as tmp:
            log = Path(tmp) / 'startup'
            env = dict(os.environ, TMPDIR=tmp, COMITIA_SERVER_URL='http://127.0.0.1:1',
                       COMITIA_RS_SQLITE_PATH=str(Path(tmp) / 'unrelated.db'))
            with log.open('w') as stream, subprocess.Popen(
                ['bash', 'scripts/demo.sh', '--serve'], cwd=ROOT, env=env, stdout=stream
            ) as process:
                try:
                    deadline = time.monotonic() + 180
                    while 'Press Ctrl+C' not in log.read_text():
                        self.assertIsNone(process.poll(), 'demo stopped before it was ready')
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(0.1)
                    expected = block(read('docs/USING-COMITIA.md'), '## Isolated demo', 'text')
                    self.assertIn(expected, log.read_text())
                    url = re.search(r'^Inspector (http://127[.]0[.]0[.]1:\d+/ui/)$', log.read_text(), re.M)[1]
                    with urllib.request.urlopen(url, timeout=5) as response:
                        self.assertIn(b'Comitia', response.read())
                    token = Path(re.search(r'^Observer token file (.+)$', log.read_text(), re.M)[1])
                    self.assertEqual(token.stat().st_mode & 0o777, 0o600)
                    self.assertNotIn(token.read_text().strip(), log.read_text())
                    self.assertFalse((Path(tmp) / 'unrelated.db').exists())
                finally:
                    process.terminate()
                    process.wait(timeout=20)
                self.assertFalse(token.parent.exists())

    @unittest.skipUnless(shutil.which('cargo') and shutil.which('jq'), 'cargo and jq are required for executable recipes')
    def test_executable_demo_and_lease_recipe(self):
        using = read('docs/USING-COMITIA.md')
        self.assertEqual(block(using, '## Isolated demo'), 'bash scripts/demo.sh')
        self.assertEqual(block(read('docs/CONNECTING.md'), '## Temporary demo'), 'bash scripts/demo.sh --serve')
        assignment = json.loads(block(using, '## Addressed messages', 'json'))
        assignment_template = shlex.quote(json.dumps(assignment))
        mcp_steps = [': >"$demo/mcp.token"']
        table = read('docs/task-validation.md')
        for name in ('create_task', 'claim_task', 'renew_task', 'complete_task'):
            arguments = json.loads(re.search(r'\| `' + name + r'` \| `(.*?)`', table)[1])
            request = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                       'params': {'name': name, 'arguments': arguments}}
            raw = shlex.quote(json.dumps(request))
            mcp_steps.append(f"printf 'MCP {name}\\n' >&2")
            mcp_steps.append(f"mcp_json=$(printf '%s' {raw} | jq -c --arg context \"$context_id\" --arg task \"${{mcp_task_id:-}}\" --rawfile token \"$demo/mcp.token\" "
                             "'walk(if type == \"string\" then if . == \"CONTEXT_ID\" then $context elif . == \"TASK_ID\" then $task elif . == \"CLAIM_TOKEN\" or . == \"NEW_TOKEN\" then $token else . end else . end)' "
                             "| demo_call)")
            mcp_steps.append("printf '%s' \"$mcp_json\" | jq -e '.result.isError != true and .result.structuredContent.result != null' >/dev/null")
            if name == 'create_task':
                mcp_steps.append('mcp_task_id=$(printf "%s" "$mcp_json" | jq -r .result.structuredContent.result.ID)')
            elif name in ('claim_task', 'renew_task'):
                mcp_steps.append('printf "%s" "$mcp_json" | jq -jr .result.structuredContent.result.Token >"$demo/mcp.token"')
            else:
                mcp_steps.append('test "$(printf "%s" "$mcp_json" | jq -r .result.structuredContent.result.Status)" = completed')

        with tempfile.TemporaryDirectory(prefix='comitia-docs-') as home:
            env = {k: v for k, v in os.environ.items() if not k.startswith('COMITIA_')}
            env.setdefault("CARGO_HOME", str(Path.home() / ".cargo"))
            env.setdefault("RUSTUP_HOME", str(Path.home() / ".rustup"))
            env.update(HOME=home, TMPDIR=home)
            # The documented launcher uses its saved credential, independent of the caller's environment.
            script = '\n'.join([
                'source scripts/demo.sh', 'demo_start', 'demo_launcher',
                '''demo_call() { { printf '%s\\n' '{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"docs-test","version":"1"}}}'; cat; } | python3 tests/conformance/stdio.py "$demo/demo-mcp" mcp | jq -c 'if .error then error(.error.message) elif .id == 1 then . else empty end'; }''',
                'COMITIA_CREDENTIAL=invalid "$demo/demo-mcp" server-info >/dev/null',
                "printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"server_info\",\"arguments\":{}}}' | demo_call | jq -e '.result.structuredContent.result.features | length > 0' >/dev/null",
                *mcp_steps,
                'demo_lease',
                """jq -e --slurpfile first "$demo/claim.json" '
                    .claim.token != $first[0].claim.token and
                    .claim.task.lease_version > $first[0].claim.task.lease_version
                    ' "$demo/renewed.json" >/dev/null""",
                """if jq -c '.claim | {task_id:.task.id,claim_token:.token,lease_version:.task.lease_version}' "$demo/claim.json" |
                    agent_call tasks/complete 2>"$demo/stale.log"; then exit 1; fi""",
                'grep -q "stale task claim" "$demo/stale.log"',
                """jq -e '.task.status == "completed"' "$demo/completed.json" >/dev/null""",
                # Install only the macOS wrapper's fixture files under the temporary HOME.
                'mac_root="$HOME/Library/Application Support/Comitia"',
                'mkdir -p "$mac_root/bin" "$mac_root/credentials"',
                'cp "$demo/comitia" "$mac_root/bin/comitia"',
                'cp scripts/comitia_local.py "$mac_root/bin/comitia-local"',
                'chmod 700 "$mac_root/bin/comitia-local"',
                'printf "%s" "$owner_json" > "$mac_root/credentials/owner.json"',
                '''jq -n --arg url "$COMITIA_SERVER_URL" '{server_url:$url}' > "$mac_root/service.json"''',
                '''jq -n --arg id "$workspace_id" '{workspace_id:$id}' > "$mac_root/local-context.json"''',
                'chmod 600 "$mac_root/credentials/owner.json"',
                'source scripts/local/pair.sh', 'pair_dir="$demo"', 'pair_sessions',
                '''jq -e --arg task "$task_id" '.Task.ID == $task and (.Token | length > 0)' "$claim_file" >/dev/null''',
                'test "$(jq -r .context_id "$file_a")" = "$(jq -r .context_id "$file_b")"',
                f'''printf "%s" {assignment_template} | jq --arg task "$task_id" --arg recipient "$(printf "%s" "$session_b" | jq -r .session_id)" ' .task_id=$task | .recipient_session_ids=[$recipient]' > "$demo/assignment.json"''',
                '"$local_wrapper" --session-file "$file_a" send --context-id "$context_id" --dedupe-key assignment --envelope-file "$demo/assignment.json" >/dev/null',

            ])
            result = subprocess.run(['bash', '-c', script], cwd=ROOT, env=env, capture_output=True, text=True, timeout=180)
            self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == '__main__':
    unittest.main()
