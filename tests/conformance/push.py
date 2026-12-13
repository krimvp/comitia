"""Both MCP generations against a disposable daemon. No external credentials."""
import argparse
from contextlib import ExitStack
import http.client
import json
from pathlib import Path
import secrets
import select
import subprocess
import tempfile
import time

from run import serve

VERSION = "2026-07-28"
PREFIX = "io.modelcontextprotocol/"
META = {PREFIX+"protocolVersion": VERSION, PREFIX+"clientCapabilities": {}}


def rpc(method, ident=1, **params):
    return {"jsonrpc":"2.0", "id":ident, "method":method, "params":{"_meta":META, **params}}


def request(server, token, frame, status=200, **extra):
    headers = {"Content-Type":"application/json", "Authorization":f"Bearer {token}",
               "Accept":"application/json, text/event-stream", "Mcp-Method":frame["method"],
               "MCP-Protocol-Version":VERSION}
    if frame["method"] in ("tools/call", "resources/read"):
        headers["Mcp-Name"] = frame["params"].get("name") or frame["params"]["uri"]
    with_connection = http.client.HTTPConnection("127.0.0.1", server.port, timeout=8)
    with_connection.request("POST", "/mcp", json.dumps(frame), headers | extra)
    res = with_connection.getresponse()
    expected = (status,) if isinstance(status, int) else status
    assert res.status in expected, (frame["method"], expected, res.status)
    if res.getheader("Content-Type").startswith("text/event-stream"):
        return res
    with res:
        return json.load(res)


def event(res):
    while line := res.readline():
        if line.startswith(b"data:"):
            return json.loads(line[5:])
    raise AssertionError("unexpected stream closure")



def stdio(server, owner, token, cid, uri):
    """Check multiplexing, cancellation and an optional channel startup check."""
    sender = server.post(owner, "contexts/access", context_id=cid)["session_id"]
    env = {"HOME":server.home, "COMITIA_CREDENTIAL":token, "COMITIA_AGENT_INSTANCE":"observer",
           "COMITIA_CLAUDE_CONTEXT":cid, "COMITIA_CLAUDE_SENDER":sender}
    with subprocess.Popen([server.binary,"--server-url",f"http://127.0.0.1:{server.port}","mcp"],
                          cwd=server.home,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL,bufsize=0) as proc:
        def send(obj):
            proc.stdin.write(json.dumps(obj).encode()+b"\n")

        def read():
            assert select.select([proc.stdout],[],[],8)[0], "no stdio reply"
            line = proc.stdout.readline()
            assert line and token.encode() not in line
            return json.loads(line)

        def cancel(ident):
            send({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":ident}})

        try:
            send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})
            result = read()["result"]
            assert result["protocolVersion"] == "2025-11-25" and "resultType" not in result
            assert "claude/channel" in result["capabilities"]["experimental"]
            send({"jsonrpc":"2.0","method":"notifications/initialized"})
            notice = read()
            assert notice["method"] == "notifications/claude/channel"
            assert "private review" not in str(notice)
            send(rpc("subscriptions/listen", 3, notifications={"resourceSubscriptions":[uri]}))
            assert read()["params"]["_meta"][PREFIX+"subscriptionId"] == 3
            send(rpc("tools/call", 4, name="wait_messages", arguments={"context_id":cid,"after":2}))
            send(rpc("ping", 5))
            assert read()["id"] == 5
            cancel(4)
            server.post(owner,"messages/append",context_id=cid,message={"body":"second","dedupe_key":"2"})
            notices = [read(),read()]
            assert {v["method"] for v in notices} == {"notifications/resources/updated","notifications/claude/channel"}
            cancel(3)
            send(rpc("ping", 6))
            assert read()["id"] == 6
            server.post(owner,"messages/append",context_id=cid,message={"body":"third","dedupe_key":"3"})
            assert read()["method"] == "notifications/claude/channel"
            send(rpc("ping", 7))
            assert read()["id"] == 7
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            assert proc.returncode == 0


def test(server, owner):
    post = server.post
    wid = post(owner, "workspaces/create", name="pilot")["workspace"]["id"]
    def create(name):
        return post(owner, "contexts/create", create_context={"workspace_id":wid, "name":name})["context"]["id"]
    cid, other = create("review"), create("private")
    token = post(owner, "contexts/assign", context_id=cid, name="human",
                 role="observer", ttl_seconds=600)["token"]
    def call(*args, **kwargs):
        return request(server, token, *args, **kwargs)
    info = call(rpc("server/discover"))["result"]
    assert info["capabilities"]["resources"]["subscribe"]
    assert info["resultType"] == "complete"
    assert set(info["supportedVersions"]) >= {VERSION,"2025-11-25","2025-06-18"}
    assert call(rpc("ping"), 400, **{"Mcp-Method":"tools/call"})["error"]["code"] == -32020
    assert call(rpc("ping", _meta={PREFIX+"protocolVersion":VERSION}), 400)["error"]["code"] == -32602
    assert call(rpc("bad/method"), 404)["error"]["code"] == -32601
    unknown = rpc("ping", _meta=META | {PREFIX+"protocolVersion":"2030-01-01"})
    assert call(unknown,400,**{"MCP-Protocol-Version":"2030-01-01"})["error"]["code"] == -32022
    uri = f"comitia://contexts/{cid}/messages"
    hidden = uri.replace(cid,other)
    resources = call(rpc("resources/list"))["result"]["resources"]
    assert uri in [r["uri"] for r in resources] and other not in json.dumps(resources)
    assert "error" in call(rpc("resources/read",uri=hidden),400)
    listen = rpc("subscriptions/listen", "s", notifications={"resourceSubscriptions":[uri,hidden]})
    with ExitStack() as stack:
        for i in range(4):
            stream = stack.enter_context(call(listen | {"id":i}))
            assert event(stream)["params"]["_meta"][PREFIX+"subscriptionId"] == i
        assert call(listen,429)["error"]["code"] == -32000
        # Other credentials can still open a listener.
        with request(server,owner,listen) as stream:
            assert event(stream)["method"] == "notifications/subscriptions/acknowledged"
    # Confirm that disconnected listeners have released their slots.
    for _ in range(30):
        res = call(listen, (200, 429))
        if isinstance(res, http.client.HTTPResponse):
            break
        time.sleep(.05)
    else:
        raise AssertionError("disconnect did not release a subscription slot")
    with res:
        ack = event(res)
        assert ack["method"] == "notifications/subscriptions/acknowledged"
        assert ack["params"]["notifications"] == {"resourceSubscriptions":[uri]}
        post(owner, "messages/append", context_id=cid, message={"body":"private review","dedupe_key":"1"})
        update = event(res)
        assert update["method"] == "notifications/resources/updated"
        assert update["params"]["uri"] == uri and "private review" not in json.dumps(update)
        assert update["params"]["_meta"][PREFIX+"subscriptionId"] == "s"
        assert post(token,"messages/cursor",context_id=cid)["cursor"] == 0
        assert "private review" in json.dumps(call(rpc("resources/read",uri=uri)))
    task_caps = META | {PREFIX+"clientCapabilities":{"extensions":{PREFIX+"tasks":{}}}}
    handle = call(rpc("tools/call",_meta=task_caps,name="watch_conversation",
                      arguments={"context_id":cid}))["result"]["taskId"]
    filter_tasks = {"taskIds":[handle]}
    missing = rpc("subscriptions/listen",notifications=filter_tasks)
    assert call(missing,400)["error"]["code"] == -32021
    with call(rpc("subscriptions/listen", 21, _meta=task_caps, notifications=filter_tasks)) as res:
        assert event(res)["params"]["notifications"] == filter_tasks
        post(owner, "messages/append", context_id=cid, message={"body":"watch","dedupe_key":"watch"})
        notice = event(res)
        assert notice["method"] == "notifications/tasks"
        assert notice["params"]["taskId"] == handle and notice["params"]["status"] == "completed"
        assert notice["params"]["_meta"][PREFIX+"subscriptionId"] == 21
        assert notice["params"]["result"]["structuredContent"]["sequence"] == 2
        assert event(res)["result"]["resultType"] == "complete"
    assert info["ttlMs"] == 0 and info["cacheScope"] == "private"
    for r in resources:
        assert "contents" in call(rpc("resources/read",uri=r["uri"]))["result"]
    send = rpc("tools/call",name="send_message",arguments={"context_id":cid,"body":"denied","dedupe_key":"deny"})
    assert call(send,400,**{"Mcp-Name":"list_contexts"})["error"]["code"] == -32020
    assert call(send)["result"]["isError"]
    assert call(rpc("subscriptions/listen",notifications={"resourceSubscriptions":[uri]*9}),400)["error"]["code"] == -32602
    stdio(server,owner,token,cid,uri)
    # Replay across a gap, then revoke while a fresh stream is open.
    with call(listen) as res:
        assert event(res)["method"] == "notifications/subscriptions/acknowledged"
        assert len(post(token,"messages/replay",context_id=cid,from_cursor=True)["messages"]) == 4
        assert post(token,"messages/cursor",context_id=cid)["cursor"] == 0
        session = post(token,"contexts/access",context_id=cid)["session_id"]
        post(owner,"sessions/revoke",session_id=session)
        post(owner,"messages/append",context_id=cid,message={"body":"hidden","dedupe_key":"4"})
        end = event(res)
        assert end["id"] == "s" and end["result"]["resultType"] == "complete"
        assert not res.read().strip()
    assert call(listen,401)["code"] == "unauthenticated"
    print("MCP legacy, discovery, SSE, stdio, channel, cancellation, replay and revocation passed")



def mixed(bridge, server, token, cid):
    """Use only the original client contract across an upgrade boundary."""
    from stdio import exchange
    calls = [
        {"id":1, "method":"initialize", "params":{"protocolVersion":"2025-06-18","capabilities":{}}},
        {"method":"notifications/initialized"},
        {"id":2, "method":"tools/call", "params":{"name":"message_cursor","arguments":{"context_id":cid}}},
        {"id":3, "method":"tools/call", "params":{"name":"wait_messages",
          "arguments":{"context_id":cid,"after":0,"timeout_seconds":1}}},
        {"id":4, "method":"tools/call", "params":{"name":"replay_messages",
          "arguments":{"context_id":cid,"from_cursor":True}}},
    ]
    frames = "".join(json.dumps(dict(jsonrpc="2.0",**item))+"\n" for item in calls)
    replies = exchange([bridge,"--server-url",f"http://127.0.0.1:{server.port}","mcp"],
                       frames,cwd=server.home,env={"HOME":server.home,"COMITIA_CREDENTIAL":token})
    results = [json.loads(line)["result"] for line in replies.splitlines()]
    assert results[0]["protocolVersion"] == "2025-06-18"
    assert results[1]["structuredContent"]["result"]["sequence"] == 0
    assert results[2]["structuredContent"]["result"][0]["Sequence"] == 1
    assert results[2] == results[3]


def check_pair(daemon, bridge):
    with tempfile.TemporaryDirectory() as home:
        db = ["--db","test.db"]
        boot = subprocess.run([daemon,*db,"bootstrap","--name","owner"],cwd=home,
            env={"HOME":home,"COMITIA_BOOTSTRAP_CREDENTIAL":secrets.token_hex(32)},
            check=True,capture_output=True,timeout=10)
        owner = json.loads(boot.stdout)["credential"]["Token"]
        with serve(daemon,home,db) as server:
            ws = server.post(owner,"workspaces/create",name="team")["workspace"]["id"]
            ctx = {"name":"demo","workspace_id":ws}
            cid = server.post(owner,"contexts/create",create_context=ctx)["context"]["id"]
            server.post(owner,"messages/append",context_id=cid,message={"body":"one","dedupe_key":"1"})
            mixed(bridge,server,owner,cid)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--previous", type=Path, help="Also test both directions with a previous bridge and daemon")
    args = parser.parse_args()
    binary = args.binary.resolve()
    if args.previous:
        previous=args.previous.resolve(strict=True)
        check_pair(binary,previous)
        check_pair(previous,binary)
        print("Previous bridge and daemon both passed mixed-version startup replay and long polling")
    with tempfile.TemporaryDirectory() as home:
        db = ["--db","test.db"]
        boot = subprocess.run([binary,*db,"bootstrap","--name","owner"],cwd=home,
            env={"HOME":home,"COMITIA_BOOTSTRAP_CREDENTIAL":secrets.token_hex(32)},
            check=True,capture_output=True,timeout=10)
        with serve(binary,home,db) as server:
            test(server,json.loads(boot.stdout)["credential"]["Token"])
