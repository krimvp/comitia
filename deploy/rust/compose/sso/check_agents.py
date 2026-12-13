"""Exercise managed service accounts only on the disposable SSO check stack."""
import http.client
import json
import os
from pathlib import Path
import select
import ssl
import subprocess
import sys
import tempfile
import time

EXPORT = Path("scripts/sso-demo.sh")
BINARY = Path(sys.argv[1]).resolve()


def read(name):
    result = subprocess.run(["docker", "compose", "exec", "-T", "comitia", "cat",
                             "/data/local/" + name], check=True, capture_output=True)
    return result.stdout.decode().strip()


def export(name, directory):
    subprocess.run(["bash", EXPORT, "agent", name, directory], check=True, timeout=15)
    path = directory / "agent.json"
    assert directory.stat().st_mode & 0o077 == 0 and path.stat().st_mode & 0o077 == 0
    return path


def call(path, route, expected=0, **body):
    res = subprocess.run([BINARY, "--agent-file", path, "call", route], input=json.dumps(body),
                         env={"HOME": str(path.parent)}, timeout=20, capture_output=True, text=True)
    assert json.loads(path.read_text())["client_secret"] not in res.stdout + res.stderr
    assert res.returncode == expected, (route, "unexpected exit status", res.returncode)
    if expected == 0:
        return json.loads(res.stdout)


def probe(proc, ident, context):
    frame = {"jsonrpc": "2.0", "id": ident, "method": "tools/call",
             "params": {"name": "get_context", "arguments": {"context_id": context}}}
    proc.stdin.write(json.dumps(frame).encode() + b"\n")
    assert select.select([proc.stdout], [], [], 20)[0], "no MCP response"
    result = json.loads(proc.stdout.readline())["result"]
    assert not result.get("isError") and context in json.dumps(result), "MCP access failed"


def exercise(home):
    cid = read("context")
    worker = export("review-worker", home / "worker")
    reader = export("audit-reader", home / "reader")
    for path, name, allowed in [(worker, "review-worker", True), (reader, "audit-reader", False)]:
        access = call(path, "contexts/access", context_id=cid)
        assert access["session_id"] == read(name + ".id") and access["can_post"] is allowed
        assert not access["admin"]
        call(path, "agents/list", 4, context_id=cid)
        call(path, "messages/append", 0 if allowed else 4, context_id=cid,
             message={"dedupe_key": name, "body": "Review complete."})

    # Validate file privacy and endpoint pinning before making a request.
    link = home / "link"
    link.symlink_to(reader)
    call(link, "server_info", 1)
    reader.chmod(0o644)
    try:
        call(reader, "server_info", 1)
    finally:
        reader.chmod(0o600)
    for extra in ({"COMITIA_CREDENTIAL": "other"}, {"COMITIA_SERVER_URL": "https://other.invalid"}):
        run = subprocess.run([BINARY, "--agent-file", reader, "server-info"], env=extra,
                             timeout=10, capture_output=True)
        assert run.returncode != 0 and b"agent file requires" in run.stderr

    tls = ssl.create_default_context(cafile=str(worker.parent / "ca.crt"))
    headers = {"Authorization": "Bearer " + read("owner.token"),
               "Content-Type": "application/json", "X-Comitia-Wire": "canonical"}

    def admin(op, **fields):
        conn = http.client.HTTPSConnection("127.0.0.1", 8443, context=tls, timeout=10)
        try:
            conn.request("POST", "/v1/agents/" + op, json.dumps(dict(context_id=cid, **fields)), headers)
            response = conn.getresponse()
            assert response.status == 200, (op, response.status)
            return json.load(response)
        finally:
            conn.close()

    def wait(sid, action):
        end = time.monotonic() + 40
        while time.monotonic() < end:
            item = next(a for a in admin("list")["agents"] if a["session_id"] == sid)
            if item["action"] == action and item["synced"] == item["generation"]:
                return item["subject"]
            time.sleep(0.5)
        raise AssertionError("provider did not acknowledge " + action)

    with subprocess.Popen([BINARY, "--agent-file", worker, "mcp"], env={"HOME": str(home)},
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          bufsize=0) as proc:
        try:
            probe(proc, 1, cid)
            # Keycloak demo agent access tokens expire after two minutes.
            deadline = time.monotonic() + 122
            created = admin("create", mode="managed", owner="QA", name="Smoke", role="reader")
            sid = created["session_id"]
            subject = wait(sid, "create")
            assert subject and "token" not in created
            path = export(sid, home / "initial")
            assert call(path, "contexts/access", context_id=cid)["session_id"] == sid
            for action in ("rotate", "disable", "enable", "retire"):
                admin("update", session_id=sid, action=action)
                assert wait(sid, action) == subject
                call(path, "server_info", 3)
                if action in ("rotate", "enable"):
                    time.sleep(1.05)
                    path = export(sid, home / action)
                    assert call(path, "contexts/access", context_id=cid)["session_id"] == sid
            print("Keycloak lifecycle passed. Waiting for the first MCP token to expire.", flush=True)
            time.sleep(max(0, deadline - time.monotonic()))
            probe(proc, 2, cid)
        finally:
            proc.terminate()


if __name__ == "__main__":
    if not os.environ.get("COMPOSE_PROJECT_NAME", "").startswith("comitia-sso-check-"):
        sys.exit("Use scripts/check.sh sso with a temporary Compose project.")
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp))
    print("Agent permissions, provider changes and MCP token renewal passed")
