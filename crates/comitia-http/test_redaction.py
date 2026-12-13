"""Run a disposable Rust daemon against an in-process OTLP HTTP collector."""

import argparse
from contextlib import contextmanager
import http.client
import http.server
import json
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import threading
import time
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[2] / "tests/conformance"))
from run import Server
from push import event as read_event, request, rpc, META


@contextmanager
def collector():
    signals = {}

    class Receiver(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            if self.headers.get("Content-Type") != "application/x-protobuf":
                self.send_error(400)
                return
            signals.setdefault(self.path, []).append(self.rfile.read(int(self.headers["Content-Length"])))
            self.send_response(200)
            self.end_headers()

        def log_message(self, *args):
            pass

    with http.server.HTTPServer(("127.0.0.1", 0), Receiver) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}", signals
        finally:
            server.shutdown()
            thread.join(timeout=5)


def exercise(binary, home):
    with collector() as (endpoint, signals):
        env = {"HOME": str(home), "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}
        args = [binary, "--db", "fixture.sqlite"]
        output = subprocess.check_output(
            [*args, "bootstrap", "--name", "owner"], cwd=home, env=env,
            timeout=15, stderr=subprocess.DEVNULL,
        )
        owner = json.loads(output)["credential"]["Token"]
        marker = secrets.token_hex(18)
        log = home / "daemon.log"
        with log.open("wb") as stream:
            proc = subprocess.Popen(
                [*args, "serve", "--listen", "127.0.0.1:0"], cwd=home,
                env={"HOME": str(home), "OTEL_EXPORTER_OTLP_ENDPOINT": endpoint,
                     "OTEL_METRICS_EXPORTER": "otlp"},
                stderr=stream, stdout=subprocess.PIPE,
            )
            try:
                deadline = time.monotonic() + 15
                while proc.poll() is None and time.monotonic() < deadline:
                    match = re.search(rb'listen="127\.0\.0\.1:(\d+)"', log.read_bytes())
                    if match:
                        break
                    time.sleep(0.025)
                else:
                    raise RuntimeError("Rust listener did not start")

                for route, data, status in [
                    ("workspaces/create", {"name": marker}, 200),
                    (marker, {}, 404),
                ]:
                    client = http.client.HTTPConnection("127.0.0.1", int(match[1]), timeout=5)
                    try:
                        client.request("POST", "/v1/" + route, json.dumps(data), {
                            "Content-Type": "application/json",
                            "Authorization": "Bearer " + owner,
                            "X-Request-ID": marker,
                            "baggage": "tid=" + marker,
                        })
                        response = client.getresponse()
                        payload=json.loads(response.read())
                        if route == "workspaces/create":
                            wid=payload["workspace"]["ID"]
                        if response.status != status:
                            raise RuntimeError("unexpected HTTP response")
                    finally:
                        client.close()
                server=Server(binary,home,int(match[1]))
                cid=server.post(owner,"contexts/create",create_context={"workspace_id":wid,"name":marker})["context"]["id"]
                agent = server.post(owner, "agents/create", context_id=cid, mode="native",
                                    role="reader", name=marker, owner=marker)
                sid = agent["session_id"]
                server.post(agent["token"], "contexts/access", context_id=cid)
                fresh = server.post(owner, "agents/update", context_id=cid,
                                    session_id=sid, action="rotate")
                server.post(owner, "agents/list", context_id=cid)
                listen=rpc("subscriptions/listen",marker, _meta=META | {"comitia.dev/reconnect":True},
                           notifications={"resourceSubscriptions":[f"comitia://contexts/{cid}/messages"]})
                with request(server,owner,listen) as stream:
                    assert read_event(stream)["method"] == "notifications/subscriptions/acknowledged"
                    server.post(owner,"messages/append",context_id=cid,message={"body":marker,"dedupe_key":marker})
                    assert read_event(stream)["method"] == "notifications/resources/updated"
            finally:
                proc.terminate()
                try:
                    stdout, _ = proc.communicate(timeout=20)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise RuntimeError("daemon failed to drain") from None

    if proc.returncode != 0 or set(signals) != {"/v1/traces", "/v1/metrics"}:
        raise RuntimeError("expected both signals during daemon shutdown")
    traces = b"".join(signals["/v1/traces"])
    metrics = b"".join(signals["/v1/metrics"])
    if b"service.instance.id" not in traces or b"service.instance.id" not in metrics:
        raise RuntimeError("missing replica identity")
    for metric in (b"comitia.subscription.active", b"comitia.subscription.reconnects",
                   b"comitia.subscription.dispatch.duration",b"comitia.subscription.coalesced"):
        if metric not in metrics:
            raise RuntimeError("missing subscription telemetry")
    for data in [stdout, log.read_bytes(), traces, metrics]:
        if any(value.encode() in data for value in (owner, marker, cid, sid, agent["token"], fresh["token"])):
            raise RuntimeError("private request data found in diagnostics")
    events = [json.loads(line) for line in log.read_bytes().splitlines() if line.startswith(b"{")]
    if [event["status"] for event in events] != [200, 404] + [200] * 7:
        raise RuntimeError("missing request completion event")
    for event in events:
        request_id = event["request_id"].encode()
        if request_id not in traces or request_id in metrics or not event.get("trace_id"):
            raise RuntimeError("invalid log, trace and metric correlation")
    print("Rust daemon log and OTLP redaction checks passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as home:
        exercise(args.binary.resolve(strict=True), Path(home))
