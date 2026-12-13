"""Black-box compatibility scenarios for a Comitia server and CLI binary."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import http.client
import hashlib
import json
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time
import traceback

from stdio import exchange
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "migration"))
from fixture import snapshot_v1


def check(condition, message):
    if not condition:
        raise AssertionError(message)


@contextmanager
def serve(binary, home, database):
    # Let the OS assign a free port. Read the bound address without forwarding
    # diagnostics or sending credentials to an unrelated process on a fixed port.
    with tempfile.NamedTemporaryFile(dir=home) as log:
        proc = subprocess.Popen(
            [binary, *database, "serve", "--listen", "127.0.0.1:0"],
            cwd=home, env={"HOME": home}, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=log,
        )
        try:
            deadline = time.monotonic() + 15
            while proc.poll() is None and time.monotonic() < deadline:
                match = re.search(rb'listen="127\.0\.0\.1:(\d+)"', Path(log.name).read_bytes())
                if match:
                    yield Server(binary, home, int(match[1]))
                    return
                time.sleep(0.025)
            raise AssertionError("serve did not announce a loopback listener")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise AssertionError("serve failed to shut down") from None
        check(proc.returncode == 0, "serve shutdown failed")


class Server:
    def __init__(self, binary, home, port):
        self.binary = binary
        self.home = home
        self.port = port

    def cli(self, token, *args, stdin="", exit_code=0):
        proc = subprocess.run(
            [self.binary, "--server-url", f"http://127.0.0.1:{self.port}", *args],
            env={"HOME": self.home, "COMITIA_CREDENTIAL": token}, cwd=self.home,
            input=stdin, text=True, capture_output=True, timeout=15,
        )
        check(proc.returncode == exit_code, f"{args[0]} expected exit {exit_code}")
        return proc.stdout

    def post(self, token, route, *, error=None, canonical=True, **body):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = f"Bearer {token}"
        if canonical:
            headers["X-Comitia-Wire"] = "canonical"
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.request("POST", "/v1/" + route, json.dumps(body), headers)
            res = conn.getresponse()
            data = json.loads(res.read())
        finally:
            conn.close()
        expected = {None: 200, "invalid": 400, "unauthenticated": 401, "forbidden": 403,
                    "not_found": 404, "conflict": 409, "stale_claim": 409}[error]
        check(res.status == expected, f"{route} expected {expected}, got {res.status}")
        check(res.headers.get("Cache-Control") == "no-store", f"{route} cache policy")
        check(res.headers.get("X-Request-ID"), f"{route} request ID")
        if error:
            check(data["code"] == error, f"{route} expected {error}")
            check(data["request_id"] == res.headers["X-Request-ID"], f"{route} correlation")
            if expected == 401:
                check(res.headers.get("WWW-Authenticate", "").startswith("Bearer "), "challenge")
        elif canonical:
            check(res.headers.get("X-Comitia-Wire") == "canonical", f"{route} negotiation")
        return data


def check_mcp(server, token, context_id):
    protocol = "2025-06-18"
    requests = [
        {"id": 1, "method": "initialize", "params": {
            "protocolVersion": protocol, "capabilities": {},
            "clientInfo": {"name": "conformance", "version": "1"}}},
        {"method": "notifications/initialized"},
        {"id": 2, "method": "tools/list"},
        {"id": 3, "method": "tools/call", "params": {
            "name": "message_cursor", "arguments": {"context_id": context_id}}},
        {"id": 4, "method": "tools/call", "params": {
            "name": "send_message", "arguments": {
                "context_id": context_id, "body": "denied", "dedupe_key": "denied"}}},
        {"id": 5, "method": "tools/call", "params": {
            "name": "get_message_schema", "arguments": {"schema": "comitia.approval.v1"}}},
    ]
    stdin = "".join(json.dumps({"jsonrpc": "2.0", **r}) + "\n" for r in requests)
    output = exchange(
        [server.binary, "--server-url", f"http://127.0.0.1:{server.port}", "mcp"],
        stdin, env={"HOME": server.home, "COMITIA_CREDENTIAL": token}, cwd=server.home,
    )
    check(token not in output, "credential in MCP response")
    # JSON Schema regexes contain Unicode line separators. Only LF ends a frame.
    replies = [json.loads(line) for line in output.split("\n") if line]
    result = {r["id"]: r["result"] for r in replies}
    check(len(replies) == 5 and result[1]["protocolVersion"] == protocol, "MCP negotiation")
    names = {t["name"] for t in result[2]["tools"]}
    check({"message_cursor", "send_message", "replay_messages"} <= names, "MCP tools")
    check(result[3]["structuredContent"]["result"]["sequence"] == 1, "MCP cursor")
    check(result[4]["isError"] is True, "MCP observer write")
    check({"list_message_schemas", "get_message_schema"} <= names, "MCP schema discovery")
    check(result[5]["structuredContent"]["result"]["id"] == "comitia.approval.v1",
          "MCP approval contract")


def concurrent_delivery(post, token, context_id):
    """Retry the same operation concurrently, then check distinct concurrent appends."""
    def append(key):
        return post(token, "messages/append", context_id=context_id,
                    message={"dedupe_key": key, "body": "delivery " + key})["message"]

    with ThreadPoolExecutor(max_workers=8) as pool:
        repeated = list(pool.map(append, ["shared"] * 8))
        check(all(m == repeated[0] for m in repeated), "concurrent duplicate delivery")
        distinct = list(pool.map(append, [f"individual-{i}" for i in range(24)]))
    first = repeated[0]["sequence"]
    replay = post(token, "messages/replay", context_id=context_id, after=first - 1)["messages"]
    check([m["sequence"] for m in replay] == list(range(first, first + 25)), "sequence gap")
    check({m["id"] for m in replay} == {m["id"] for m in distinct + repeated}, "delivery gap")


def upgrade(home, binary, target):
    """Import a v1 fixture and reopen it with the original credentials."""
    def command(db, *args, fail=False):
        result = subprocess.run([binary, *db, "db", *args], env={"HOME": home},
                                cwd=home, capture_output=True, timeout=30)
        check((result.returncode == 0) != fail, "unexpected migration outcome for " + args[0])
        return None if fail else json.loads(result.stdout)

    source = Path(home) / "fixture.db"
    before = hashlib.sha256(source.read_bytes()).digest()
    files = ("import-sqlite", "--source", source)
    counts = command(target, *files)["imported"]
    check(counts["contexts"] == 2 and counts["messages"] >= 4
          and counts["task_mutation_receipts"] == 1 and counts["acks"] == 1,
          "imported counts")
    command(target, *files, fail=True)
    check(hashlib.sha256(source.read_bytes()).digest() == before, "source was modified")
    if target[0] == "--db":
        command(target, "backup", "--output", "snapshot.db")
        command(target, "backup", "--output", "snapshot.db", fail=True)
        target = ["--db", "restored.db"]
        command(target, "restore", "--source", "snapshot.db")
        command(target, "restore", "--source", "snapshot.db", fail=True)
    command(target, "verify")
    return target


def normalized(value):
    # The legacy store uses nanoseconds. Both Rust drivers retain microseconds.
    if isinstance(value, dict):
        return {key: (item.split(".")[0] + "." + item.split(".")[1][:6].ljust(6,"0")+"Z"
                      if key.endswith("_at") and isinstance(item, str) and "." in item else item)
                for key, item in value.items()}
    return value


def pressure(binary, home, database, owner, context_id):
    """Use a separate session per writer. All calls keep the standard 10s deadline."""
    with serve(binary, home, database) as server:
        post = server.post
        people = [post(owner, "contexts/assign", context_id=context_id, name=f"writer-{n}",
                       role="facilitator", ttl_seconds=600) for n in range(12)]

        def worker(n):
            secret = people[n]["token"]
            messages = []
            for i in range(100):
                msg = {"dedupe_key": str(i), "body": f"{n}-{i}"}
                result = post(secret, "messages/append", context_id=context_id, message=msg)["message"]
                messages.append(result)
                if i % 10 == 0:
                    retry = post(secret, "messages/append", context_id=context_id, message=msg)
                    check(retry["message"] == result, "concurrent retry mismatch")
            return messages

        with ThreadPoolExecutor(max_workers=12) as pool:
            writes = [m for batch in pool.map(worker, range(12)) for m in batch]
        check(len({m["id"] for m in writes}) == 1200, "missing or duplicate messages")
        for person in people:
            post(owner, "grants/revoke", grant_id=person["grant"]["id"])
            post(person["token"], "messages/replay", context_id=context_id, error="forbidden")
    with serve(binary, home, database) as server:
        replay = []
        for _ in range(12):
            replay.extend(server.post(owner, "messages/replay", context_id=context_id,
                                      after=len(replay), limit=100)["messages"])
        check(replay == sorted(writes, key=lambda m: m["sequence"]), "replay after restart")
        check([m["sequence"] for m in replay] == list(range(1, 1201)), "non-contiguous replay")
    print("12 writers, 1200 messages, 120 retries, revocation and restart passed")


def inherited_guidance(post, owner, parent, human, session):
    """Removing direct guidance must leave only inherited reading rights."""
    child = post(owner, "contexts/create-child", child_context={
        "parent_context_id": parent, "parent_readable": True, "name": "review notes"
    })["context"]["id"]
    grant = post(owner, "contexts/assign", context_id=child, session_id=session,
                 role="facilitator", ttl_seconds=120)["grant"]
    note = {"body": "Please review", "dedupe_key": "guidance"}
    post(human, "messages/append", context_id=child, message=note)
    for extra in ({"recipient_instances": ["agent"]},
                  {"envelope": {"schema": "comitia.discussion.v1", "payload": {}}}):
        post(human, "messages/append", context_id=child, message={**note, **extra}, error="forbidden")
    post(owner, "grants/revoke", grant_id=grant["id"])
    post(human, "messages/append", context_id=child, message=note, error="forbidden")
    access = post(human, "contexts/access", context_id=child)
    check(access["can_post"] is False and access["grants"] == [], "inherited read only")
    check(len(post(human, "messages/replay", context_id=child)["messages"]) == 1, "inherited replay")
    check(child not in {c["id"] for c in post(human, "contexts/list")["contexts"]},
          "revoked grant cannot keep inherited child in direct listing")
    post(owner, "messages/append", context_id=child, message={
        **note, "recipient_session_ids": [session]}, error="invalid")


def scenario(binary, home, database=("--db", "fixture.db"), import_v1=False, stress=False):
    target = database
    if import_v1:
        fixture = snapshot_v1(Path(home) / "fixture.db")
        owner, human, session = fixture["owner"], fixture["human"], fixture["session"]
        one, two, workspace = fixture["one"], fixture["two"], fixture["workspace"]
        note, assignment = fixture["note"], fixture["assignment"]
        claim, old = fixture["claim"], fixture["old"]
        task = old["task"]
        guidance = normalized(fixture["guidance"])
        database = upgrade(home, binary, target)
    else:
        boot = subprocess.run(
            [binary, *database, "bootstrap", "--name", "owner"],
            cwd=home, env={"HOME": home, "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)},
            stdin=subprocess.DEVNULL, capture_output=True, timeout=15,
        )
        check(boot.returncode == 0, "bootstrap failed")
        owner = json.loads(boot.stdout)["credential"]["Token"]
        with serve(binary, home, database) as server:
            post = server.post
            post(None, "contexts/list", error="unauthenticated")
            post("invalid", "contexts/list", error="unauthenticated")
            post(owner, "bootstrap", error="not_found")
            post(owner, "contexts/list", unknown=True, error="invalid")
            post(None, "messages/schemas/list", error="unauthenticated")
            post(owner, "messages/schemas/get", schema="unknown", error="not_found")
            post(owner, "messages/schemas/list", unknown=True, error="invalid")
            descriptors = post(owner, "messages/schemas/list")["message_schemas"]
            contract = Path(__file__).resolve().parents[2] / "crates/comitia-service/builtins.json"
            check(descriptors == json.loads(contract.read_text()), "built-in schema descriptor drift")
            for descriptor in descriptors:
                detail = post(owner, "messages/schemas/get", schema=descriptor["id"])
                check(detail["message_schema"] == descriptor, "schema lookup mismatch")
            workspace = post(owner, "workspaces/create", name="pilot")["workspace"]["id"]

            def create(name):
                context = {"workspace_id": workspace, "name": name}
                return post(owner, "contexts/create", create_context=context)["context"]["id"]

            one, two = create("review"), create("release")
            admin = post(owner, "contexts/access", context_id=one)
            check(admin["admin"] is True, "owner access")
            assigned = post(owner, "contexts/assign", context_id=one, name="human",
                            role="observer", ttl_seconds=600)
            human = assigned["token"]
            access = post(human, "contexts/access", context_id=one)
            session = access["session_id"]
            check(access["admin"] is False and access["can_post"] is False and
                  access["grants"] == [assigned["grant"]], "observer permissions")
            visible = post(human, "contexts/list")["contexts"]
            check([c["id"] for c in visible] == [one], "conversation isolation")
            post(human, "contexts/assign", context_id=one, name="other", role="observer",
                 ttl_seconds=60, error="forbidden")
            post(human, "messages/replay", context_id=two, error="forbidden")
            server.cli(human, "replay", "--context-id", two, exit_code=4)
            note = {"body": "Please pause", "dedupe_key": "pause",
                    "recipient_session_ids": [admin["session_id"]]}
            post(human, "messages/append", context_id=one, message=note, error="forbidden")
            seen = post(owner, "messages/append", context_id=one,
                        message={"dedupe_key": "one", "body": "review"})["message"]
            check(post(human, "messages/replay", context_id=one)["messages"] == [seen], "read")
            legacy = post(human, "messages/replay", context_id=one, canonical=False)
            check(legacy["messages"][0]["ID"] == seen["id"], "legacy response spelling")
            post(human, "messages/ack", context_id=one, after=1)
            check(post(owner, "messages/cursor", context_id=one)["cursor"] == 0, "cursor isolation")
            check_mcp(server, human, one)
            inherited_guidance(post, owner, one, human, session)

            role = {"session_id": session, "role": "facilitator", "ttl_seconds": 300}
            post(owner, "contexts/assign", context_id=one, **role, error="conflict")
            assignment = post(owner, "contexts/assign", context_id=two, **role)
            check("token" not in assignment, "existing session must keep its credential")
            post(human, "tasks/create", context_id=two, task={"title": "denied"}, error="forbidden")
            post(human, "messages/append", context_id=two, message={
                **note, "agent_instance": {"id": "worker"}}, error="forbidden")
            guidance = post(human, "messages/append", context_id=two, message=note)["message"]
            check(guidance["session_id"] == session and guidance["body"] == note["body"] and
                  guidance["envelope"]["recipient_session_ids"] == note["recipient_session_ids"],
                  "guidance attribution and routing")
            task = post(owner, "tasks/create", context_id=one, task={"title": "restart"})["task"]
            claim = {"task_id": task["id"], "operation_id": "attempt", "lease_seconds": 300}
            old = post(owner, "tasks/claim", **claim)["claim"]


    with serve(binary, home, database) as server:
        post = server.post
        cursor = server.cli(human, "cursor", "--context-id", one)
        check(json.loads(cursor)["sequence"] == 1, "durable cursor")
        retry = post(human, "messages/append", context_id=two, message=note)
        check(retry["message"] == guidance, "dedupe after restart")
        post(human, "messages/append", context_id=two, message={**note, "body": "changed"},
             error="conflict")
        replay = post(owner, "messages/replay", context_id=two)
        check(replay["messages"] == [guidance], "exactly one guidance message")

        fresh = post(owner, "tasks/claim", **claim)["claim"]
        check(fresh["task"] == old["task"] and fresh["token"] != old["token"], "claim rotation")
        finish = {"task_id": task["id"], "lease_version": old["task"]["lease_version"]}
        post(owner, "tasks/complete", **finish, claim_token=old["token"], error="stale_claim")
        done = post(owner, "tasks/complete", **finish, claim_token=fresh["token"])
        check(done["task"]["status"] == "completed", "completion by current holder")

        grant = assignment["grant"]["id"]
        post(human, "grants/revoke", grant_id=grant, error="forbidden")
        post(owner, "grants/revoke", grant_id=grant)
        post(human, "messages/append", context_id=two, message=note, error="forbidden")
        post(human, "messages/replay", context_id=two, error="forbidden")
        post(human, "contexts/get", context_id=one)
        post(owner, "sessions/revoke", session_id=session)
        post(human, "contexts/get", context_id=one, error="unauthenticated")
        server.cli(human, "replay", "--context-id", one, exit_code=3)
        concurrent_delivery(post, owner, two)
        if stress:
            context = {"workspace_id": workspace, "name": "concurrency"}
            cid = post(owner, "contexts/create", create_context=context)["context"]["id"]
    if stress:
        pressure(binary, home, database, owner, cid)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--postgres-url-file", type=Path,
                        help="private URL file for an empty disposable PostgreSQL test DB")
    parser.add_argument("--import-v1", action="store_true", help="resume a legacy SQLite fixture")
    parser.add_argument("--stress", action="store_true", help="exercise 12 simultaneous sessions")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix="comitia-contract-") as home:
            database = (["--postgres-url-file", args.postgres_url_file.resolve(), "--production", "true"]
                        if args.postgres_url_file else ["--db", "native.db" if args.import_v1 else "fixture.db"])
            scenario(args.binary.resolve(strict=True), home, database, args.import_v1, args.stress)
    except Exception as exc:
        # Never print a server-supplied value, diagnostic, response or traceback.
        reason = str(exc) if isinstance(exc, AssertionError) else type(exc).__name__
        lines = [str(f.lineno) for f in traceback.extract_tb(exc.__traceback__) if f.filename == __file__]
        raise SystemExit(f"Conformance failed at lines {'/'.join(lines)}: {reason}") from None
    print("Conformance passed for CLI, REST, MCP, access control, replay and restart fencing")
