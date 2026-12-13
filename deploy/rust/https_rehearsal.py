"""Private, disposable HTTPS rehearsal. Invoked by test_deploy.py."""

from contextlib import contextmanager
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import ssl
import subprocess
import time

HERE = Path(__file__).resolve().parent


def check(ok, message):
    if not ok:
        raise AssertionError(message)


def exercise(root, docker, pg, sql):
    """Run the release image and the chart proxy in the test database's network namespace."""
    binary = root / "current/comitia-rs"
    owner = json.loads(subprocess.check_output(
        [binary, "--config", root / "runtime.toml", "bootstrap"],
        env={"COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}, timeout=30
    ))["credential"]["Token"]
    app = root / "app"
    app.mkdir(mode=0o700)
    shutil.copyfile(root / "ca.crt", app / "ca.crt")
    # Keep the host credentials, migrator, signing keys and CA key outside both mounts.
    secret = (root / "runtime.url").read_text().split("@", 1)[0]
    (app / "url").write_text(secret + "@127.0.0.1:5432/postgres?sslmode=verify-full"
                             "&sslrootcert=/etc/comitia/ca.crt")
    (app / "url").chmod(0o400)
    (app / "config.toml").write_text('production = true\n[database]\nurl_file = "/etc/comitia/url"\n')
    tls = root / "tls"
    tls.mkdir(mode=0o700)
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                    "-subj", "/CN=localhost", "-addext", "subjectAltName=IP:127.0.0.1",
                    "-keyout", tls / "tls.key", "-out", tls / "tls.crt"],
                   capture_output=True, timeout=30, check=True)
    context = ssl.create_default_context(cafile=str(tls / "tls.crt"))
    port = int(docker("port", pg, "8443/tcp").split(":")[-1])
    image = docker("build", "-q", "-f", HERE / "Dockerfile", (root / "current").resolve())
    check(docker("image", "inspect", "-f", "{{.Config.User}}", image) == "65532:65532",
          "expected non-root image user")
    proxy = next(line.split()[1] for line in (HERE / "helm/values.yaml").read_text().splitlines()
                 if line.startswith("proxyImage:"))
    guidance = secrets.token_hex(24)
    sensitive = [owner, secret.split(":", 2)[2], guidance]

    @contextmanager
    def container(*args):
        # Match the non-root test user's private bind mounts without changing host ownership.
        check(os.getuid() != 0, "run the rehearsal as an unprivileged user")
        cid = docker("run", "-d", "--network", "container:" + pg, "--read-only", "--cap-drop=ALL",
                     "--user", f"{os.getuid()}:{os.getgid()}", "--security-opt=no-new-privileges",
                     "--pids-limit=256", "--memory=1g", *args)
        try:
            yield cid
        finally:
            docker("rm", "-f", cid)

    def request(path, token=None, body=None, status=200):
        headers = {"Content-Type": "application/json", "X-Comitia-Wire": "canonical"}
        if token:
            headers["Authorization"] = "Bearer " + token
        conn = http.client.HTTPSConnection("127.0.0.1", port, context=context, timeout=10)
        try:
            conn.request("GET" if body is None else "POST", path,
                         None if body is None else json.dumps(body), headers)
            res = conn.getresponse()
            raw = res.read()
            check(res.status == status, f"{path} expected {status}, got {res.status}")
            check(res.getheader("Strict-Transport-Security"), "missing HSTS")
            check(res.getheader("Cache-Control") == "no-store", "unexpected cache policy")
            return raw if path == "/ui/" else json.loads(raw)
        finally:
            conn.close()

    def ready():
        for _ in range(60):
            try:
                if request("/readyz")["ok"]:
                    return
            except (OSError, http.client.HTTPException, AssertionError):
                time.sleep(0.2)
        raise AssertionError("HTTPS readiness deadline exceeded")

    with container("-v", f"{app}:/etc/comitia:ro", image) as daemon, container(
        "--tmpfs", "/tmp:mode=1777", "-v", f"{tls}:/tls:ro", "-v", f"{HERE}/helm/files:/config:ro",
        "--entrypoint", "/usr/sbin/nginx", proxy, "-e", "stderr", "-c", "/config/nginx.conf", "-g", "daemon off;"
    ) as edge:
        ready()
        check(b"Comitia" in request("/ui/"), "inspector unavailable")
        request("/v1/contexts/list", body={}, status=401)
        workspace = request("/v1/workspaces/create", owner, {"name": "team"})["workspace"]["id"]
        cid = request("/v1/contexts/create", owner, {
            "create_context": {"workspace_id": workspace, "name": "review"}})["context"]["id"]

        def assign(role):
            response = request("/v1/contexts/assign", owner,
                               {"context_id": cid, "name": role, "role": role, "ttl_seconds": 300})
            sensitive.append(response["token"])
            return response

        observer = assign("observer")
        writer = assign("facilitator")
        payload = {"context_id": cid, "message": {"body": guidance, "dedupe_key": "guidance"}}
        request("/v1/messages/append", observer["token"], payload, 403)
        sent = request("/v1/messages/append", writer["token"], payload)["message"]
        rpc = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": "replay_messages", "arguments": {"context_id": cid}}}
        replay = request("/mcp", observer["token"], rpc)
        check(guidance in json.dumps(replay["result"]["structuredContent"]), "MCP replay failed")

        # Simulate lost pooled connections and failed logins on this disposable database only.
        sql("ALTER ROLE comitia_runtime NOLOGIN")
        try:
            sql("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename='comitia_runtime'")
            request("/readyz", status=503)
            check(request("/healthz")["ok"], "database loss failed liveness")
        finally:
            sql("ALTER ROLE comitia_runtime LOGIN")
        ready()
        docker("stop", "--time", "15", daemon)
        check(docker("inspect", "-f", "{{.State.ExitCode}}", daemon) == "0", "unclean shutdown")
        docker("start", daemon)
        ready()
        retried = request("/v1/messages/append", writer["token"], payload)["message"]
        check(sent == retried, "committed message changed after restart")
        request("/v1/sessions/revoke", owner, {"session_id": observer["grant"]["session_id"]})
        request("/mcp", observer["token"], rpc, 401)
        for cid in (daemon, edge):
            logs = subprocess.run(["docker", "logs", cid], text=True, capture_output=True,
                                  check=True, timeout=10)
            check(all(value not in logs.stdout + logs.stderr for value in sensitive),
                  "sensitive value in container logs")
