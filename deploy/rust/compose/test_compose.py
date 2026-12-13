"""Exercise a fresh local stack on a Docker-assigned loopback port."""
import http.client
import json
import os
from pathlib import Path
import secrets
import subprocess

ROOT = Path(__file__).resolve().parents[3]


def test_stack():
    project = "comitia-check-" + secrets.token_hex(8)

    def compose(*args):
        return subprocess.check_output(
            ["docker", "compose", "-f", "compose.yaml", "-p", project, *args],
            cwd=ROOT, env=dict(os.environ, COMITIA_LOCAL_PORT="0"), text=True,
        ).strip()

    def start(*options):
        compose("up", "--wait", "--wait-timeout", "60", *options)
        host, port = compose("port", "comitia", "8080").split(":")
        assert host == "127.0.0.1"
        return int(port)

    def request(path, data=None, status=200, **headers):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            if data is None:
                conn.request("GET", path, headers=headers)
            else:
                conn.request("POST", path, json.dumps(data), {
                    "Content-Type": "application/json", "X-Comitia-Wire": "canonical", **headers,
                })
            response = conn.getresponse()
            assert response.status == status, (path, response.status)
            return response.read()
        finally:
            conn.close()

    def api(route, **data):
        return json.loads(request("/v1/" + route, data, Authorization="Bearer " + token))

    try:
        port = start("--build")
        request("/readyz")
        request("/", status=302)
        assert b"Conversation inspector" in request("/ui/")
        request("/ui/", Host="invalid.example", status=403)
        request("/v1/contexts/list", {}, status=401)
        token = compose("exec", "-T", "comitia", "cat", "/data/local/owner.token")
        assert token and token not in compose("logs")
        context, = api("contexts/list")["contexts"]
        assert context["name"] == "Review"
        cid = context["id"]
        sent = api("messages/append", context_id=cid, message={"body": "Hello", "dedupe_key": "test"})
        compose("down")
        port = start()
        welcome, replayed = api("messages/replay", context_id=cid)["messages"]
        assert welcome["body"].startswith("Welcome to Comitia")
        assert replayed["id"] == sent["message"]["id"]
        assert token not in compose("logs")
        print("Compose startup, inspector, authentication, logs and persistent replay passed")
    finally:
        compose("down", "--volumes", "--rmi", "local")


if __name__ == "__main__":
    test_stack()
