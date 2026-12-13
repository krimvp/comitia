"""Run from the repository root with a matching Rust daemon."""
import io
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

import wake

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/conformance"))
from run import serve

BINARY = Path(os.environ.get("COMITIA_BINARY", ROOT / "target/debug/comitia-rs")).resolve()


class TestWake(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = Path(temp.name)
        env = {"HOME": str(home), "COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)}
        database = ["--db", "wake.db"]
        boot = subprocess.run([BINARY, *database, "bootstrap", "--name", "owner"],
                              env=env, cwd=home, capture_output=True, check=True, timeout=10)
        self.owner = json.loads(boot.stdout)["credential"]["Token"]
        self.server = self.enterContext(serve(BINARY, home, database))
        self.url = f"http://127.0.0.1:{self.server.port}"
        post = self.server.post
        wid = post(self.owner, "workspaces/create", name="pilot")["workspace"]["id"]
        self.cid = post(self.owner, "contexts/create",
                        create_context={"workspace_id": wid, "name": "review"})["context"]["id"]
        self.sid = post(self.owner, "contexts/access", context_id=self.cid)["session_id"]
        role = post(self.owner, "contexts/assign", context_id=self.cid, name="human",
                    role="facilitator", ttl_seconds=300)
        self.guide, self.peer = role["token"], role["grant"]["session_id"]
        self.token = home / "token"
        self.token.write_text(self.owner)
        self.token.chmod(0o600)
        self.command = home / "harness"
        self.called = home / "called"
        self.command.write_text("""#!/bin/sh
set -eu
test "$#" = 0
test -z "${UNWANTED+x}"
test -z "${COMITIA_CREDENTIAL+x}"
test -z "${HOME+x}"
if read -r line; then exit 1; fi
echo woke >>called
""")
        self.command.chmod(0o700)
        self.args = (self.url, self.token, self.cid, "worker", self.command)

    def cli(self):
        return [sys.executable, Path(wake.__file__), "--server-url", self.url, "--credential-file",
                self.token, "--context-id", self.cid, "--instance", "worker",
                "--command", self.command]

    def send(self, actor, **fields):
        self.server.post(actor, "messages/append", context_id=self.cid, message={
            "body": "a message must never become executable input", "dedupe_key": secrets.token_hex(16),
            **fields})

    def test_startup_filtering_cursor_and_no_ack(self):
        def startup():
            env = {"UNWANTED": "secret", "COMITIA_CREDENTIAL": "secret"}
            result = subprocess.run([*self.cli(), "--once"], env=env,
                                    capture_output=True, timeout=10)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (0, b"", b""))
        self.send(self.owner, agent_instance={"id": "worker"})
        self.send(self.owner, recipient_instances=["other"])
        self.send(self.owner, recipient_instances=["worker"], recipient_session_ids=[self.peer])
        startup()
        self.assertFalse(self.called.exists())
        self.send(self.guide, recipient_session_ids=[self.sid])
        startup()
        self.assertEqual(self.called.read_text(), "woke\n")
        params = dict(context_id=self.cid, agent_instance="worker")
        self.assertEqual(self.server.post(self.owner, "messages/cursor", **params)["cursor"], 0)
        self.server.post(self.owner, "messages/ack", after=4, **params)
        startup()
        self.assertEqual(self.called.read_text(), "woke\n")
        worker = wake.Worker(*self.args)
        worker.mode("wait")
        worker.check()
        self.assertEqual(worker.seen, 4)

    def test_running_watcher_stops_after_revocation(self):
        def wakes(count):
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                if self.called.exists() and self.called.read_text() == "woke\n"*count:
                    return
                time.sleep(0.05)
            self.fail("unexpected number of wakes")
        self.send(self.guide)
        with subprocess.Popen(self.cli(), stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                wakes(1)
                self.send(self.owner, recipient_instances=["other"])
                time.sleep(1.25)
                self.assertEqual(self.called.read_text(), "woke\n")
                self.send(self.guide)
                wakes(2)
                self.server.post(self.owner, "sessions/revoke", session_id=self.sid)
                out, err = proc.communicate(timeout=6)
                self.assertEqual((proc.returncode, out), (1, b""))
                self.assertNotIn(self.owner.encode(), err)
                self.assertNotIn(b"a message", err)
            finally:
                if proc.poll() is None:
                    proc.kill()

    def test_stream_and_revocation(self):
        worker = wake.Worker(*self.args)
        worker.check()
        with worker.stream() as stream:
            self.send(self.guide)
            next(stream)
            worker.check()
            worker.check()
            self.assertEqual(self.called.read_text(), "woke\n")
            self.send(self.guide)
            self.server.post(self.owner, "sessions/revoke", session_id=self.sid)
            with self.assertRaises(wake.Refused):
                worker.check()
            self.assertEqual(self.called.read_text(), "woke\n")

    def test_fallback_and_replay(self):
        worker = wake.Worker(*self.args)
        self.send(self.guide)
        self.assertEqual(worker.mode("auto"), "stream")
        with patch.object(worker, "stream", side_effect=wake.Unsupported):
            with patch.object(worker, "wait", side_effect=KeyboardInterrupt):
                with self.assertRaises(KeyboardInterrupt):
                    worker.run("auto")
        self.assertEqual(self.called.read_text(), "woke\n")
        self.send(self.guide)
        worker.wait()
        worker.check()
        self.assertEqual(self.called.read_text(), "woke\nwoke\n")
        with patch.object(worker, "call", return_value={"server_info": {
                "features": ["agent_instances", "replay_filters", "strict_recipients"]}}):
            self.assertEqual(worker.mode("auto"), "replay")

    def test_stream_reconnect_with_gap(self):
        worker = wake.Worker(*self.args)
        self.assertEqual(worker.mode("auto"), "stream")
        with worker.stream():
            worker.check()
        self.send(self.guide)
        with worker.stream():
            worker.check()
        self.assertEqual(self.called.read_text(), "woke\n")

    def test_transient_failures_back_off(self):
        worker = wake.Worker(*self.args)
        with patch.object(worker, "mode", side_effect=[OSError, OSError, wake.Refused]):
            with patch.object(wake.time, "sleep") as pause:
                with self.assertRaises(wake.Refused):
                    worker.run("auto")
                self.assertEqual([call.args for call in pause.call_args_list], [(1,), (2,)])
        self.assertFalse(self.called.exists())

    def test_trust_boundaries(self):
        for url in ("http://example.org", "https://victim@example.org", self.url + "/other"):
            with self.assertRaises(wake.Refused):
                wake.Worker(url, *self.args[1:])
        for file in (self.token, self.command):
            file.chmod(0o777)
            with self.assertRaises(wake.Refused):
                wake.Worker(*self.args)
            file.chmod(0o700)

    def test_sse_comments_and_size_limit(self):
        source = b': ping\r\n\r\ndata: {"a":\r\ndata: 1}\r\n\r\n'
        self.assertEqual(list(wake.frames(io.BytesIO(source))), [{"a": 1}])
        with self.assertRaises(wake.Refused):
            list(wake.frames(io.BytesIO(b"data: " + b"x"*100000)))


if __name__ == "__main__":
    unittest.main()
