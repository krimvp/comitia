"""Fresh kind cluster only. Exercise a bundled pilot and two pods sharing PostgreSQL."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import secrets
import selectors
import ssl
import subprocess
import sys
import tempfile

import quickstart

HERE = Path(__file__).resolve().parent


def run(*cmd, **kwargs):
    return subprocess.run(cmd, check=True, stdout=subprocess.PIPE, timeout=kwargs.pop("timeout", 180),
                          text=True, **kwargs).stdout.strip()


@contextmanager
def endpoint(kube, target, ca, host):
    """Use a fresh TLS connection per call. Check the Service name through the tunnel."""
    tls = ssl.create_default_context(cafile=ca)
    with subprocess.Popen([*kube, "port-forward", "--address", "127.0.0.1", target, ":8443"],
                          stdout=subprocess.PIPE, text=True) as tunnel:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(tunnel.stdout, selectors.EVENT_READ)
                line = tunnel.stdout.readline() if selector.select(15) else ""
            port = int(re.search(r":([0-9]+) ->", line)[1])

            def request(path, token=None, expected=200, **args):
                conn = HTTPConnection("127.0.0.1", port, timeout=12)
                try:
                    conn.connect()
                    conn.sock = tls.wrap_socket(conn.sock, server_hostname=host)
                    headers = {"Host": host}
                    if token:
                        headers.update({"Authorization": "Bearer " + token,
                                        "Content-Type": "application/json", "X-Comitia-Wire": "canonical"})
                        conn.request("POST", "/v1/" + path, json.dumps(args), headers)
                    else:
                        conn.request("GET", path, headers=headers)
                    reply = conn.getresponse()
                    body = reply.read()
                    if reply.status != expected:
                        raise AssertionError(f"{path}: HTTP {reply.status}, expected {expected}")
                    return json.loads(body) if token else body
                finally:
                    conn.close()
            request("/readyz")
            request("/ui/")
            yield request
        finally:
            tunnel.terminate()


def exercise(context, root):
    kube = ["kubectl", "--context", context, "-n", "coordination"]
    helm = ["helm", "upgrade", "--install", "--kube-context", context, "-n", "coordination",
            "--wait", "--timeout", "2m"]
    pilot = root / "pilot"
    admin = json.loads((pilot / "owner.json").read_text())["credential"]["Token"]

    def pods(release):
        selector = f"app.kubernetes.io/name=comitia,app.kubernetes.io/instance={release}"
        return run(*kube, "get", "pods", "-l", selector, "-o", "name").splitlines()

    with endpoint(kube, pods("pilot")[0], pilot / "service/ca.crt", "pilot-comitia.coordination.svc") as post:
        workspace = post("workspaces/create", admin, name="Cluster test")["workspace"]["id"]
        cid = post("contexts/create", admin, create_context={"workspace_id": workspace,
                                                             "name": "Replication"})["context"]["id"]
        observer = post("contexts/assign", admin, name="Reader", role="observer",
                        ttl_seconds=600, context_id=cid)
        post("messages/append", observer["token"], 403, context_id=cid,
             message={"dedupe_key": "denied", "body": "denied"})

    # Keep the pilot database, stop its writers and use it as an external
    # service for a second release. No external storage or credentials needed.
    run(*helm, "pilot", HERE / "helm", "-f", pilot / "paused.yaml")
    remaining = pods("pilot")
    if remaining:
        run(*kube, "wait", "--for=delete", *remaining, "--timeout=90s")
    ip = run(*kube, "get", "pod", "pilot-pg-0", "-o", "jsonpath={.status.podIP}")
    host = "team-comitia.coordination.svc"
    ca = root / "team"
    quickstart.certificate(ca, host)
    run(*kube, "create", "secret", "tls", "team-tls", "--cert", ca / "tls.crt", "--key", ca / "tls.key")
    run(*kube, "apply", "-f", "-", input=json.dumps({
        "apiVersion": "networking.k8s.io/v1", "kind": "NetworkPolicy", "metadata": {"name": "team-db"},
        "spec": {"podSelector": {"matchLabels": {"app.kubernetes.io/name": "comitia-postgresql"}},
                 "policyTypes": ["Ingress"], "ingress": [{"ports": [{"port": 5432}], "from": [
                     {"podSelector": {"matchLabels": {"app.kubernetes.io/instance": "team"}}}]}]}}))
    image = json.loads((pilot / "values.yaml").read_text())["image"]
    run(*helm, "team", HERE / "helm", "-f", "-", input=json.dumps({
        "image": image, "runtimeSecret": "pilot-runtime", "tlsSecret": "team-tls",
        "databaseCA": True, "replicaCount": 2, "databaseCIDRs": [ip + "/32"]}))
    first, second = pods("team")
    with ExitStack() as stack:
        servers = [stack.enter_context(endpoint(kube, name, ca / "ca.crt", host)) for name in (first, second)]

        def send(i):
            return servers[i % 2]("messages/append", admin, context_id=cid,
                                  message={"dedupe_key": str(i // 2), "body": "race"})["message"]

        with ThreadPoolExecutor(max_workers=4) as pool:
            sent = list(pool.map(send, range(16)))
        assert len({m["id"] for m in sent}) == 8
        assert all(sent[i] == sent[i + 1] for i in range(0, 16, 2))
        servers[0]("sessions/revoke", admin, session_id=observer["grant"]["session_id"])
        servers[1]("contexts/list", observer["token"], 401)
        task = servers[0]("tasks/create", admin, context_id=cid, task={"title": "Restart"})["task"]["id"]
        claim = servers[0]("tasks/claim", admin, task_id=task, lease_seconds=180)["claim"]
        run(*kube, "delete", first, "--wait=true")
        servers[1]("tasks/complete", admin, task_id=task, lease_version=claim["task"]["lease_version"],
                   claim_token=claim["token"])
        replay = servers[1]("messages/replay", admin, context_id=cid)["messages"]
        assert [m["sequence"] for m in replay] == list(range(1, 12))
        assert {m["id"] for m in replay[:8]} == {m["id"] for m in sent}
    run(*kube, "rollout", "status", "deployment/team-comitia", "--timeout=120s")
    print("HTTPS, access, duplicate sends, revocation, lease completion, pod replacement and replay passed")


def backup(context, root):
    kube = ["kubectl", "--context", context, "-n", "coordination"]
    helm = ["helm", "upgrade", "--kube-context", context, "-n", "coordination",
            "--wait", "--timeout", "2m"]
    # Stop team before changing the pilot PostgreSQL authentication rules.
    run(*helm, "team", HERE / "helm", "--reuse-values", "--set", "maintenance=true")
    db = [*kube, "exec", "-i", "pilot-pg-0", "--", "psql", "-XqAt", "-U", "postgres",
          "-d", "comitia", "-v", "ON_ERROR_STOP=1"]
    run(*db, input="""CREATE ROLE comitia_backup LOGIN;
        GRANT CONNECT ON DATABASE comitia TO comitia_backup;
        GRANT USAGE ON SCHEMA comitia TO comitia_backup;
        GRANT SELECT ON ALL TABLES IN SCHEMA comitia TO comitia_backup;""")
    password = secrets.token_hex(24)
    run(*db, "-c", "\\password comitia_backup", input=password + "\n" + password + "\n",
        stderr=subprocess.PIPE)
    credentials = root / "pgpass"
    credentials.write_text("pilot-pg.coordination.svc:5432:comitia:comitia_backup:" + password + "\n")
    run(*kube, "create", "secret", "generic", "backup", f"--from-file={credentials}",
        f"--from-file={root / 'pilot/database/ca.crt'}")
    run(*kube, "apply", "-f", "-", input=json.dumps({
        "apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": {"name": "archives"},
        "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "1Gi"}}}}))
    run(*helm, "pilot", HERE / "helm", "-f", root / "pilot/values.yaml",
        "--set", "backup.enabled=true,backup.secret=backup,backup.claim=archives")
    run(*kube, "create", "job", "archive", "--from=cronjob/pilot-backup")
    run(*kube, "wait", "job/archive", "--for=condition=complete", "--timeout=90s")
    assert "Verified Comitia archive" in run(*kube, "logs", "job/archive")
    print("Scheduled backup template produced a verified PostgreSQL archive")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", required=True, help="Registry image by digest accessible to the test node")
    parser.add_argument("--binary", type=Path, default=HERE.parents[1] / "target/release/comitia-rs")
    args = parser.parse_args()
    if not re.fullmatch(quickstart.IMAGE, args.image):
        parser.error("Use a pinned image digest")
    os.umask(0o077)
    name = "comitia-" + secrets.token_hex(6)
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        os.environ["KUBECONFIG"] = str(root / "config")
        context = "kind-" + name
        try:
            run("kind", "create", "cluster", "--name", name, "--wait", "120s", timeout=300)
            run("kubectl", "--context", context, "create", "namespace", "coordination")
            run(sys.executable, HERE / "quickstart.py", "install", "--context", context, "--image",
                args.image, "--directory", root / "pilot", "--binary", args.binary, "--storage", "1Gi",
                timeout=2700)
            exercise(context, root)
            backup(context, root)
        finally:
            run("kind", "delete", "cluster", "--name", name)


if __name__ == "__main__":
    main()
