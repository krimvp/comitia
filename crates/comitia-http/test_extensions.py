"""Exercise opt-in extensions on a disposable daemon and fresh stdio bridges."""
import argparse
import hashlib
import http.client
import itertools
import json
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests/conformance"))
from run import serve
from stdio import exchange

PREFIX = "io.modelcontextprotocol/"
MIME = "text/html;profile=mcp-app"
CAPS = {"extensions": {PREFIX + "tasks": {}, PREFIX + "skills": {}, PREFIX + "ui": {"mimeTypes": [MIME]}},
        "elicitation": {"form": {}}}
REQUESTS = itertools.count(1)


def call(server, token, method, *, caps=CAPS, error=None, http_status=None, **params):
    params["_meta"] = {PREFIX + "protocolVersion": "2026-07-28", PREFIX + "clientCapabilities": caps,
                       PREFIX + "clientInfo": {"name": "extensions-test", "version": "1"}}
    rpc = {"jsonrpc": "2.0", "id": next(REQUESTS), "method": method, "params": params}
    if http_status is None:
        result = exchange([server.binary, "--server-url", f"http://127.0.0.1:{server.port}", "mcp"],
                          json.dumps(rpc) + "\n", cwd=server.home,
                          env={"HOME": server.home, "COMITIA_CREDENTIAL": token})
    else:
        headers = {"Authorization": f"Bearer {token}", "Content-Type": "application/json",
                   "Accept": "application/json, text/event-stream", "Mcp-Method": method,
                   "MCP-Protocol-Version": "2026-07-28"}
        if method in ("tasks/get", "tasks/update", "tasks/cancel"):
            headers["Mcp-Name"] = params["taskId"]
        if method == "tools/call":
            headers["Mcp-Name"] = params["name"]
        conn = http.client.HTTPConnection("127.0.0.1", server.port, timeout=10)
        try:
            conn.request("POST", "/mcp", json.dumps(rpc), headers)
            reply = conn.getresponse()
            assert reply.status == http_status
            result = reply.read().decode()
        finally:
            conn.close()
    assert token not in result
    reply = json.loads(result)
    if error:
        assert reply["error"]["code"] == error
        return reply["error"]
    return reply["result"]


def run(binary, home):
    db = ["--sqlite-path", str(Path(home) / "store.db")]
    boot = subprocess.run([binary, *db, "bootstrap", "--name", "owner"], cwd=home, capture_output=True,
                          env={"HOME": home, "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)},
                          timeout=15, check=True)
    owner = json.loads(boot.stdout)["credential"]["Token"]
    with serve(binary, home, db) as server:
        post = server.post
        workspace = post(owner, "workspaces/create", name="pilot")["workspace"]["id"]
        cid = post(owner, "contexts/create", create_context={"workspace_id": workspace, "name": "day"})["context"]["id"]
        ctx = {"context_id": cid}
        viewer = post(owner, "contexts/assign", **ctx, role="observer", name="viewer", ttl_seconds=600)
        writer = post(owner, "contexts/assign", **ctx, role="facilitator", name="writer", ttl_seconds=600)["token"]
        reader = viewer["token"]

        advertised = call(server, reader, "server/discover")["capabilities"]["extensions"]
        assert PREFIX + "skills" in advertised and PREFIX + "tasks" in advertised
        names = {"view_conversation", "ask_guidance", "watch_conversation"}
        assert not names.intersection(t["name"] for t in call(server, reader, "tools/list", caps={})["tools"])
        tools = {t["name"]: t for t in call(server, reader, "tools/list")["tools"]}
        assert names.issubset(tools)
        skill = call(server, reader, "skills/list")["skills"][0]
        assert call(server, reader, "skills/get", uri=skill["uri"])["skill"] == skill
        for resource in skill["resources"]:
            page = call(server, reader, "resources/read", uri=resource["uri"])["contents"][0]["text"].encode()
            assert resource["size"] == len(page)
            assert resource["digest"] == "sha256:" + hashlib.sha256(page).hexdigest()
        call(server, reader, "resources/read", uri="skill://comitia/../Cargo.toml", error=-32602)
        uri = tools["view_conversation"]["_meta"]["ui"]["resourceUri"]
        ui = call(server, reader, "resources/read", uri=uri)["contents"][0]
        assert ui["mimeType"] == MIME and "ui/initialize" in ui["text"] and "innerHTML" not in ui["text"]

        watch = call(server, reader, "tools/call", name="watch_conversation", arguments=ctx)
        assert watch["resultType"] == "task" and watch["status"] == "working"
        handle = watch["taskId"]
        missing = call(server, reader, "tasks/get", taskId=handle, caps={}, error=-32021, http_status=400)
        assert PREFIX + "tasks" in missing["data"]["requiredCapabilities"]["extensions"]
        call(server, writer, "tasks/get", taskId=handle, error=-32602)
        call(server, reader, "tasks/get", taskId=handle + "X", error=-32602)
        assert call(server, reader, "tasks/get", taskId=handle)["status"] == "working"
        assert call(server, reader, "tasks/update", taskId=handle, inputResponses={})["resultType"] == "complete"
        args = {"name": "ask_guidance", "arguments": ctx}
        call(server, writer, "tools/call", caps={}, error=-32021, **args)
        assert call(server, reader, "tools/call", **args)["isError"]
        form = call(server, writer, "tools/call", **args)
        assert form["resultType"] == "input_required" and form["inputRequests"]["guide"]["method"] == "elicitation/create"
        answer = {"guide": {"action": "accept", "content": {"guidance": "<b>Wait</b>"}}}
        declined = call(server, writer, "tools/call", **args, requestState=form["requestState"],
                        inputResponses={"guide": {"action": "decline"}})
        assert not declined["structuredContent"]["sent"]
        assert not post(reader, "messages/replay", **ctx)["messages"]
        form = call(server, writer, "tools/call", **args)
        call(server, writer, "tools/call", **args, requestState=form["requestState"] + "X",
             inputResponses=answer, error=-32602)
        call(server, owner, "tools/call", **args, requestState=form["requestState"],
             inputResponses=answer, error=-32602)

        wrong = call(server, writer, "tools/call", **args)
        other = post(owner, "contexts/create", create_context={"workspace_id": workspace, "name": "night"})["context"]["id"]
        post(owner, "contexts/assign", context_id=other, role="facilitator", ttl_seconds=120,
             session_id=post(writer, "contexts/access", **ctx)["session_id"])
        call(server, writer, "tools/call", name="ask_guidance", arguments={"context_id":other},
             requestState=wrong["requestState"], inputResponses=answer, error=-32602)
        assert not post(owner, "messages/replay", context_id=other)["messages"]

    with serve(binary, home, db) as server:
        for _ in range(2):
            sent = call(server, writer, "tools/call", http_status=200, **args, requestState=form["requestState"],
                        inputResponses=answer)
            assert sent["structuredContent"]["sent"]
        complete = call(server, reader, "tasks/get", taskId=handle, http_status=200)
        assert complete["status"] == "completed" and complete["result"]["structuredContent"]["sequence"] == 1
        assert call(server, reader, "tasks/cancel", taskId=handle)["resultType"] == "complete"
        view = call(server, reader, "tools/call", name="view_conversation", arguments=ctx)
        rows = view["structuredContent"]["messages"]
        assert len(rows) == 1 and rows[0]["body"] == "<b>Wait</b>"
        assert "dedupe_key" not in rows[0]
        assert server.post(reader, "messages/cursor", **ctx)["cursor"] == 0
        server.post(owner, "grants/revoke", grant_id=viewer["grant"]["id"])
        call(server, reader, "tasks/get", taskId=handle, error=-32602)
        assert call(server, reader, "tools/call", name="view_conversation", arguments=ctx)["isError"]
    print("MCP extension discovery, skill digests, app, guidance retries, durable watches and revocation passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    with tempfile.TemporaryDirectory() as work:
        run(str(parser.parse_args().binary.resolve()), work)
