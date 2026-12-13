"""Issue short-lived test JWTs locally and verify binding, revocation and attribution."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

from agents import exercise_agents
from run import check, serve


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def exercise(binary, home, postgres=None):
    db = ["--postgres-url-file", postgres] if postgres else ["--db", "fixture.db"]
    env = {"HOME": home, "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}
    owner = json.loads(subprocess.check_output([binary, *db, "bootstrap"], cwd=home, env=env))
    admin = owner["credential"]["Token"]
    with serve(binary, home, db) as server:
        post = server.post
        workspace = post(admin, "workspaces/create", name="demo")["workspace"]["id"]
        cid = post(admin, "contexts/create", create_context={
            "name": "first", "workspace_id": workspace})["context"]["id"]
        human = post(admin, "contexts/assign", context_id=cid, name="human",
                     role="facilitator", ttl_seconds=600, federated_only=True)
        check("token" not in human, "federated-only assignment leaked a local token")
        reader = post(admin, "contexts/assign", context_id=cid, name="reader",
                      role="observer", ttl_seconds=600)
        second = post(admin, "contexts/create", create_context={
            "name": "second", "workspace_id": workspace})["context"]["id"]

    def openssl(*args, data=None):
        return subprocess.run(["openssl", *args], input=data, capture_output=True,
                              cwd=home, check=True, timeout=15).stdout

    openssl("genrsa", "-out", "private.pem", "2048")
    n = openssl("rsa", "-in", "private.pem", "-modulus", "-noout").decode().split("=")[1]
    policy = Path(home) / "policy.toml"
    provisioner = "cp_" + secrets.token_hex(32)
    sid = human["grant"]["session_id"]
    policy.write_text(f'''issuer = "https://login.example.org/team"
audience = "urn:comitia:test"
required_group = "staff"
[agents]
enabled = true
provisioner_sha256 = "{hashlib.sha256(provisioner.encode()).hexdigest()}"
[[group_roles]]
group = "reviewers"
context_id = "{cid}"
role = "observer"
[[group_roles]]
group = "leads"
context_id = "{cid}"
role = "facilitator"
[[group_roles]]
group = "engineering"
context_id = "{second}"
role = "observer"
[keys]
key1 = {{ n = "{encode(bytes.fromhex(n))}", e = "AQAB" }}
[bindings]
human = "{sid}"
reader = "{reader['grant']['session_id']}"
''')
    policy.chmod(0o600)
    db.extend(["--identity-policy", policy])
    subprocess.run([binary, *db, "config", "validate"], cwd=home, env={"HOME": home},
                   stdout=subprocess.DEVNULL, check=True)

    def issue(subject="human", group="staff", lifetime=300, *, client_id=None):
        now = int(time.time())
        claims = {"iss": "https://login.example.org/team", "aud": "urn:comitia:test",
                  "sub": subject, "groups": group if isinstance(group, list) else [group], "iat": now, "exp": now + lifetime}
        if client_id is not None:
            claims["client_id"] = client_id
        header = {"alg": "RS256", "kid": "key1", "typ": "at+jwt"}
        data = ".".join(encode(json.dumps(v).encode()) for v in (header, claims))
        sig = openssl("dgst", "-sha256", "-sign", "private.pem", data=data.encode())
        return data + "." + encode(sig)

    with serve(binary, home, db) as server:
        post = server.post
        for rejected in [issue(group="other"), issue(subject="unbound"),
                         issue(lifetime=0), reader["token"]]:
            post(rejected, "contexts/list", error="unauthenticated")
        token = issue()
        read = issue("reader")
        post(token, "contexts/get", context_id=second, error="forbidden")
        post(read, "contexts/get", context_id=cid)
        post(read, "messages/append", context_id=cid, error="forbidden",
             message={"dedupe_key": "denied", "body": "denied"})
        post(token, "messages/append", context_id=cid,
             message={"dedupe_key": "guide", "body": "pause"})
        post(token, "audit/list", context_id=cid, error="forbidden")
        audit = post(admin, "audit/list", context_id=cid)["events"]
        check(any(e["authentication"] == "oidc" and e["session_id"] == sid
                  and e["operation"] == "messages/append" for e in audit), "audit attribution")
        post(token, "instances/resume", context_id=cid,
             instance={"id": "test"}, resume={"checkpoint": "one"})
        items = post(read, "instances/list", context_id=cid)["instances"]
        check(items[0]["resume"]["checkpoint"] == "one", "resume metadata")
        with ThreadPoolExecutor(max_workers=1) as pool:
            waiting = pool.submit(post, token, "messages/wait", context_id=cid, after=1,
                                  page=True, timeout_seconds=4, error="forbidden")
            time.sleep(0.35)
            post(admin, "grants/revoke", grant_id=human["grant"]["id"])
            waiting.result(timeout=5)
        post(token, "messages/replay", context_id=cid, error="forbidden")
        post(admin, "sessions/revoke", session_id=reader["grant"]["session_id"])
        post(read, "contexts/list", error="unauthenticated")
        # A group account may switch rights without gaining a permanent grant.
        view = issue("new-person", ["staff", "reviewers"])
        lead = issue("new-person", ["staff", "reviewers", "leads"])
        engineering = issue("new-person", ["staff", "engineering"])
        post(issue("new-person", ["leads"]), "contexts/list", error="unauthenticated")
        with serve(binary, home, db) as other, ThreadPoolExecutor(max_workers=8) as pool:
            def access(i):
                return (server if i % 2 else other).post(
                    view, "contexts/access", context_id=cid)
            accounts = list(pool.map(access, range(8)))
            user = accounts[0]["session_id"]
            check(all(a["session_id"] == user and a["group_role"] == "observer"
                      and not a["can_post"] for a in accounts), "concurrent provisioning")
            post(lead, "users/list", error="forbidden")
            directory = post(admin, "users/list")["users"]
            check(len(directory) == 1 and directory[0]["session_id"] == user
                  and directory[0]["subject"] == "new-person", "directory")
            post(admin, "sessions/mint", principal_id=directory[0]["principal_id"],
                 ttl_seconds=300, error="forbidden")
            post(admin, "contexts/assign", context_id=second, session_id=user,
                 role="facilitator", ttl_seconds=300, error="forbidden")
            post(lead, "tasks/create", context_id=cid, task={"title": "no"}, error="forbidden")
            post(lead, "messages/append", context_id=cid,
                 message={"body": "no", "dedupe_key": "no", "agent_instance": {"id": "test"}},
                 error="forbidden")
            message = {"body": "Please verify.", "dedupe_key": "group-note"}
            post(lead, "messages/append", context_id=cid, message=message)
            post(view, "messages/append", context_id=cid, message=message, error="forbidden")
            post(engineering, "messages/replay", context_id=cid, error="forbidden")
            post(view, "contexts/get", context_id=second, error="forbidden")
            check([c["id"] for c in post(engineering, "contexts/list")["contexts"]] == [second],
                  "stale group exposed another conversation")
            check(user in [p["session_id"] for p in post(admin, "participants/list", context_id=cid)
                           ["participants"]], "group participant")
            post(admin, "messages/append", context_id=cid,
                 message={"body": "Confirmed", "dedupe_key": "reply", "recipient_session_ids":[user]})
            post(admin, "sessions/revoke", session_id=user)
            other.post(lead, "contexts/list", error="unauthenticated")
        post(issue("new-person", ["staff", "leads"]), "contexts/list", error="unauthenticated")
        check(post(admin, "users/list")["users"][0]["revoked_at"], "revocation tombstone")
        exercise_agents(post, admin, provisioner, issue, cid, second)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--postgres-url-file", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as home:
        exercise(args.binary.resolve(), home, args.postgres_url_file)
    print("Signed access tokens, agent lifecycle, revocation during wait, presence and audit checks passed")
