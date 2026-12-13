"""Issue short-lived test JWTs locally and verify binding, revocation and attribution."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import secrets
import subprocess
import tempfile
import time

from run import check, serve


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def exercise(binary, home):
    db = ["--db", "fixture.db"]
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
    sid = human["grant"]["session_id"]
    policy.write_text(f'''issuer = "https://login.example.org/team"
audience = "urn:comitia:test"
required_group = "staff"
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

    def issue(subject="human", group="staff", lifetime=300):
        now = int(time.time())
        claims = {"iss": "https://login.example.org/team", "aud": "urn:comitia:test",
                  "sub": subject, "groups": [group], "iat": now, "exp": now + lifetime}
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    with tempfile.TemporaryDirectory() as home:
        exercise(parser.parse_args().binary.resolve(), home)
    print("Signed access tokens, revocation during wait, presence and audit checks passed")
